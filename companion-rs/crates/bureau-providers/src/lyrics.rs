//! Synced lyrics for the Music page, from LRCLIB (https://lrclib.net). Opt-in.
//!
//! Off unless config.toml has `[media]` `lyrics = true`. When it is on, the artist, title, album
//! and length of the track that is playing are sent to lrclib.net (over HTTPS) to look its lyrics
//! up; nothing else leaves the computer. With it off, nothing here ever touches the network.
//!
//! - `parse_lrc`: LRC text -> timed lines (several timestamps per line, `[offset:]`, metadata tags
//!   ignored). `line_at`: the line being sung at a position.
//! - `LyricsStore`: what was found, per track: in memory and in a small file next to config.toml
//!   (the same file as the Python companion's), least recently used first out (`MAX_TRACKS`). A
//!   track with no synced lyrics is remembered too (`MISS_TTL_S`), so it is not asked about again
//!   at every play.
//! - `Lrclib`: the two requests (`/api/get`, then `/api/search`), over a `WebGet`.
//! - `Lyrics`: the three together, blocking, with a backoff after a network error so a flaky link
//!   is not hammered.
//! - `LyricsFeed`: the line being sung and the next, sent when the line changes, kept in step with
//!   what the media feed has *sent* (`MediaSent`).
//!
//! Only *synced* lyrics are used. Instrumental tracks and tracks with plain (unsynced) lyrics
//! only show nothing: there is no line to follow, and a plain first line would just sit there.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::atomic;
use bureau_core::board_slots;
use bureau_core::feed::{Feed, Payload, Policy, Reading, Round};
use bureau_core::protocol::Welcome;
use bureau_core::text::{clip_utf8, printable};
use serde_json::{Value, json};

use crate::media::MediaSent;
use crate::web::{Backoff, Clock, Failure, Tries, WebError, WebGet};

pub const API: &str = "https://lrclib.net/api";
/// No repo URL: it moves, and nothing personal.
pub const USER_AGENT: &str = concat!("Bureau desk display (lyrics) ", env!("CARGO_PKG_VERSION"));
/// Tracks kept on disk; the least recently used go first.
pub const MAX_TRACKS: usize = 200;
/// A track with no synced lyrics is looked up again after this.
pub const MISS_TTL_S: f64 = 7.0 * 86400.0;
/// ...and found lyrics are refreshed this often (they get corrected upstream).
pub const FOUND_TTL_S: f64 = 90.0 * 86400.0;
/// Lines per track (a long song has 150).
pub const MAX_LINES: usize = 400;
/// Per lyric line kept (the board cuts it again to what it shows).
pub const MAX_LINE_BYTES: usize = 200;
/// The cache file: 200 ordinary tracks are well under 1 MB. Over this the least recently used
/// tracks go too, and a file that is already bigger is not read: the next save replaces it.
pub const MAX_CACHE_BYTES: usize = 2 * 1024 * 1024;
/// A lrclib reply is a few KB; this is generous.
pub const MAX_REPLY_BYTES: usize = 512 * 1024;
/// A search hit this far from the track's length is another recording.
pub const DURATION_SLACK_S: f64 = 3.0;
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const ERROR_RETRY_S: f64 = 30.0;
pub const ERROR_CAP_S: f64 = 15.0 * 60.0;
pub const FILE_VERSION: i64 = 1;
/// "used" is for eviction: no need to write it at every play.
const USED_REFRESH_S: f64 = 3600.0;

/// How late a lyric line can be (it is sent only when the line changes).
pub const PERIOD: Duration = Duration::from_millis(250);
/// The player's position is whole seconds (cut, not rounded): half a second on average.
const HEAD_S: f64 = 0.5;

/// (start, text): seconds into the track.
pub type Line = (f64, String);

// ---- config --------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LyricsConfig {
    pub enabled: bool,
    /// None: in memory only.
    pub cache: Option<PathBuf>,
}

impl LyricsConfig {
    /// From `[media]` (`Config::media`: only the boolean true turns lyrics on); the cache is
    /// `lyrics-cache.json` in the config folder.
    pub fn from_section(section: bureau_core::config::media::MediaSection, dir: &Path) -> Self {
        Self {
            enabled: section.lyrics,
            cache: section.lyrics.then(|| dir.join("lyrics-cache.json")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackId {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_s: i64,
}

impl TrackId {
    pub fn new(artist: &str, title: &str, album: &str, duration_s: i64) -> Self {
        Self {
            artist: artist.into(),
            title: title.into(),
            album: album.into(),
            duration_s,
        }
    }

    pub fn key(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}",
            self.artist.trim().to_lowercase(),
            self.title.trim().to_lowercase(),
            self.duration_s
        )
    }
}

// ---- LRC -----------------------------------------------------------------------------------------

/// `<open>m:ss<.f><close>` at `pos` (m: 1-3 digits, ss: 1-2, f: 1-3, separated by `.` or `:`):
/// the seconds it names and where it ends.
fn stamp(b: &[u8], pos: usize, open: u8, close: u8) -> Option<(f64, usize)> {
    fn digits(b: &[u8], from: usize, max: usize) -> Option<(usize, usize)> {
        let n = b[from.min(b.len())..]
            .iter()
            .take(max)
            .take_while(|c| c.is_ascii_digit())
            .count();
        (n > 0).then_some((from, from + n))
    }
    let num = |(from, to): (usize, usize)| -> f64 {
        std::str::from_utf8(&b[from..to])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    if b.get(pos) != Some(&open) {
        return None;
    }
    let minutes = digits(b, pos + 1, 3)?;
    if b.get(minutes.1) != Some(&b':') {
        return None;
    }
    let seconds = digits(b, minutes.1 + 1, 2)?;
    let mut end = seconds.1;
    let mut frac = 0.0;
    if matches!(b.get(end), Some(b'.' | b':'))
        && let Some(f) = digits(b, end + 1, 3)
    {
        frac = num(f) / 10f64.powi((f.1 - f.0) as i32);
        end = f.1;
    }
    (b.get(end) == Some(&close)).then(|| (num(minutes) * 60.0 + num(seconds) + frac, end + 1))
}

/// `[ar:Band]`: a metadata tag (name letters or `#`, a value with no `]`) and nothing else on
/// the line.
fn tag(raw: &str) -> Option<(&str, &str)> {
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
    let (name, value) = inner.split_once(':')?;
    (!name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphabetic() || c == b'#')
        && !value.contains(']'))
    .then_some((name, value))
}

/// Timed lines, in time order. `[mm:ss.xx] text`; a line with several stamps (a chorus) is
/// repeated at each; `[offset:+500]` (ms; positive = the lyrics come sooner) is applied; the other
/// `[ar:...]` tags and per-word `<mm:ss.xx>` stamps are dropped. Lines with no stamp are ignored.
pub fn parse_lrc(text: &str) -> Vec<Line> {
    let mut offset = 0.0;
    let mut out: Vec<Line> = Vec::new();
    for raw in text.split(['\n', '\r']) {
        let raw = raw.trim();
        if let Some((name, value)) = tag(raw) {
            if name.eq_ignore_ascii_case("offset")
                && let Ok(ms) = value.trim().parse::<i64>()
            {
                offset = ms as f64 / 1000.0;
            }
            continue;
        }
        let b = raw.as_bytes();
        let mut stamps = Vec::new();
        let mut pos = 0;
        while let Some((seconds, end)) = stamp(b, pos, b'[', b']') {
            if stamps.len() < MAX_LINES {
                stamps.push(seconds);
            }
            pos = end;
        }
        if stamps.is_empty() {
            continue;
        }
        let rest = &raw[pos..];
        let mut words = String::with_capacity(rest.len());
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '<'
                && let Some((_, end)) = stamp(rest.as_bytes(), i, b'<', b'>')
            {
                while chars.next_if(|(j, _)| *j < end).is_some() {}
                continue;
            }
            words.push(c);
        }
        let shown = printable(&words, usize::MAX);
        let line = clip_utf8(shown.trim(), MAX_LINE_BYTES).to_string();
        if out.len() > 4 * MAX_LINES {
            break; // no song: a reply made to be large
        }
        out.extend(stamps.iter().map(|s| ((s - offset).max(0.0), line.clone())));
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(MAX_LINES);
    out.shrink_to_fit();
    out
}

/// (the line being sung at `position`, the next one with words). Before the first line the
/// current one is blank and the next is the first; after the last the next is blank.
pub fn line_at(lines: &[Line], position: f64) -> (String, String) {
    let after = lines.partition_point(|(t, _)| *t <= position);
    let current = after
        .checked_sub(1)
        .map(|i| lines[i].1.clone())
        .unwrap_or_default();
    let next = lines[after..]
        .iter()
        .map(|(_, text)| text)
        .find(|text| !text.is_empty())
        .cloned()
        .unwrap_or_default();
    (current, next)
}

// ---- the cache -----------------------------------------------------------------------------------

struct Item {
    at: f64,
    used: f64,
    /// None: no synced lyrics.
    lines: Option<Vec<Line>>,
}

impl Item {
    fn json(&self) -> Value {
        let lines = self.lines.as_ref().map_or(Value::Null, |l| {
            Value::Array(l.iter().map(|(t, s)| json!([t, s])).collect())
        });
        json!({"at": self.at, "used": self.used, "lines": lines})
    }

    /// What it takes in the file, with its key and the `:` and `,`.
    fn bytes(&self, key: &str) -> usize {
        json!(key).to_string().len() + self.json().to_string().len() + 2
    }
}

/// track key -> lines (or None: no synced lyrics). `get` returns (known, lines).
pub struct LyricsStore {
    path: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    items: Mutex<Vec<(String, Item)>>,
}

fn finite(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}

impl LyricsStore {
    pub fn new(path: Option<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        let store = Self {
            path,
            clock,
            items: Mutex::default(),
        };
        store.load();
        store
    }

    fn items(&self) -> std::sync::MutexGuard<'_, Vec<(String, Item)>> {
        self.items.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn load(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let read = || -> std::io::Result<Option<Vec<u8>>> {
            use std::io::Read;
            atomic::refuse_link(path)?;
            let mut data = Vec::new();
            std::fs::File::open(path)?
                .take(MAX_CACHE_BYTES as u64 + 1)
                .read_to_end(&mut data)?;
            Ok((data.len() <= MAX_CACHE_BYTES).then_some(data))
        };
        let data = match read() {
            Ok(Some(data)) => data,
            Ok(None) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                tracing::warn!("lyrics cache not read ({e}); starting empty");
                return;
            }
        };
        let raw: Value = match serde_json::from_slice(&data) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("lyrics cache not read ({e}); starting empty");
                return;
            }
        };
        if raw.get("v").and_then(Value::as_i64) != Some(FILE_VERSION) {
            return;
        }
        let Some(tracks) = raw.get("tracks").and_then(Value::as_object) else {
            return;
        };
        let mut items = Vec::new();
        for (key, item) in tracks.iter().take(MAX_TRACKS) {
            let Some(item) = item.as_object() else {
                continue;
            };
            let (Some(at), Some(used)) = (finite(item.get("at")), finite(item.get("used"))) else {
                continue;
            };
            let lines = match item.get("lines") {
                None | Some(Value::Null) => None,
                Some(Value::Array(list)) => {
                    let mut clean: Vec<Line> = list
                        .iter()
                        .take(MAX_LINES)
                        .filter_map(|pair| {
                            let pair = pair.as_array().filter(|p| p.len() == 2)?;
                            let text = pair[1].as_str()?;
                            let when = finite(pair.first()).filter(|w| *w >= 0.0)?;
                            let shown = printable(text, usize::MAX);
                            Some((when, clip_utf8(shown.trim(), MAX_LINE_BYTES).to_string()))
                        })
                        .collect();
                    clean
                        .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                    Some(clean)
                }
                Some(_) => continue,
            };
            items.push((key.clone(), Item { at, used, lines }));
        }
        *self.items() = items;
    }

    /// (known, lines): known false when the track was never looked up or the answer is too old.
    pub fn get(&self, key: &str) -> (bool, Option<Vec<Line>>) {
        let now = self.clock.now();
        let mut items = self.items();
        let Some(i) = items.iter().position(|(k, _)| k == key) else {
            return (false, None);
        };
        let item = &mut items[i].1;
        let ttl = if item.lines.is_none() {
            MISS_TTL_S
        } else {
            FOUND_TTL_S
        };
        if now - item.at > ttl {
            items.remove(i);
            return (false, None);
        }
        let lines = item.lines.clone();
        if now - item.used > USED_REFRESH_S {
            item.used = now;
            self.save(&items);
        }
        (true, lines)
    }

    pub fn put(&self, key: &str, lines: Option<Vec<Line>>) {
        let now = self.clock.now();
        let mut items = self.items();
        let item = Item {
            at: now,
            used: now,
            lines,
        };
        match items.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = item,
            None => items.push((key.to_string(), item)),
        }
        let mut bytes: usize = items.iter().map(|(k, i)| i.bytes(k)).sum();
        while items.len() > MAX_TRACKS || bytes > MAX_CACHE_BYTES - 64 {
            // The least recently used go first (ties: the older entry).
            let Some(oldest) =
                (0..items.len()).min_by(|a, b| items[*a].1.used.total_cmp(&items[*b].1.used))
            else {
                break;
            };
            let (key, item) = items.remove(oldest);
            bytes -= item.bytes(&key);
        }
        self.save(&items);
    }

    pub fn len(&self) -> usize {
        self.items().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn save(&self, items: &[(String, Item)]) {
        let Some(path) = &self.path else {
            return;
        };
        let tracks: serde_json::Map<String, Value> =
            items.iter().map(|(k, i)| (k.clone(), i.json())).collect();
        let data = json!({"v": FILE_VERSION, "tracks": tracks});
        let written = atomic::refuse_link(path)
            .and_then(|()| atomic::write(path, data.to_string().as_bytes()));
        if let Err(e) = written {
            tracing::debug!("lyrics cache not written: {e}");
        }
    }
}

// ---- LRCLIB --------------------------------------------------------------------------------------

/// Where lyrics come from. `Err`: trouble (network, bad reply); `Ok(None)`: none for this track.
pub trait LyricsSource: Send + Sync {
    fn find(&self, track: &TrackId) -> Result<Option<Vec<Line>>, String>;
}

pub struct Lrclib {
    web: Arc<dyn WebGet>,
}

/// The track's synced lyrics text in one LRCLIB record, if it has any.
fn synced(hit: &Value) -> Option<&str> {
    let hit = hit.as_object()?;
    let instrumental = match hit.get("instrumental") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    };
    if instrumental {
        return None;
    }
    hit.get("syncedLyrics")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
}

impl Lrclib {
    pub fn new(web: Arc<dyn WebGet>) -> Self {
        Self { web }
    }

    /// `Ok(None)` is a 404: "not found", not trouble. Empty and zero parameters are left out.
    fn json(&self, path: &str, params: &[(&str, String)]) -> Result<Option<Value>, String> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in params {
            if !value.is_empty() {
                query.append_pair(name, value);
            }
        }
        let url = format!("{API}/{path}?{}", query.finish());
        match self.web.get(
            &url,
            &[("User-Agent", USER_AGENT)],
            MAX_REPLY_BYTES,
            TIMEOUT,
        ) {
            Ok(body) => serde_json::from_slice(&body)
                .map(Some)
                .map_err(|_| "LRCLIB's reply is not JSON".to_string()),
            Err(WebError::Status(404)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl LyricsSource for Lrclib {
    fn find(&self, track: &TrackId) -> Result<Option<Vec<Line>>, String> {
        let mut hits: Vec<Value> = Vec::new();
        if !track.album.is_empty() && track.duration_s != 0 {
            let exact = self.json(
                "get",
                &[
                    ("artist_name", track.artist.clone()),
                    ("track_name", track.title.clone()),
                    ("album_name", track.album.clone()),
                    ("duration", track.duration_s.to_string()),
                ],
            )?;
            hits.extend(exact);
        }
        if !hits.iter().any(|h| synced(h).is_some()) {
            let found = self.json(
                "search",
                &[
                    ("artist_name", track.artist.clone()),
                    ("track_name", track.title.clone()),
                ],
            )?;
            hits = match found {
                Some(Value::Array(list)) => list,
                _ => Vec::new(),
            };
            if track.duration_s != 0 {
                let length = track.duration_s as f64;
                let off = |h: &Value| {
                    (h.get("duration").and_then(Value::as_f64)).map(|d| (d - length).abs())
                };
                hits.retain(|h| h.is_object() && off(h).is_some_and(|o| o <= DURATION_SLACK_S));
                hits.sort_by(|a, b| {
                    off(a)
                        .partial_cmp(&off(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
        }
        for hit in &hits {
            if let Some(text) = synced(hit) {
                let lines = parse_lrc(text);
                if lines.iter().any(|(_, s)| !s.is_empty()) {
                    return Ok(Some(lines));
                }
            }
        }
        Ok(None)
    }
}

// ---- all three -----------------------------------------------------------------------------------

/// What to do for a track now (`Lyrics::look`).
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// Nothing to ask: its lines, or None when it has no synced lyrics.
    Known(Option<Vec<Line>>),
    /// Not known yet: `lookup` may be started.
    Ask,
    /// Not known, and not to be asked now: a lookup is running, or the last one failed and the
    /// wait after it isn't over.
    Wait,
}

/// `lookup(track)`: blocking. -> (done, lines): done false = could not ask now (error or backing
/// off; try again later); lines None = this track has no synced lyrics.
pub struct Lyrics {
    enabled: bool,
    source: Box<dyn LyricsSource>,
    store: LyricsStore,
    /// The lookups' retry cycle (LRCLIB takes no key: nothing is ever refused).
    retry: Mutex<(Tries, Backoff)>,
    clock: Arc<dyn Clock>,
    /// A lookup is running: one at a time, whichever feed (session) asked.
    busy: AtomicBool,
}

/// Clears `busy` when a lookup ends, however it ends.
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Lyrics {
    pub fn new(
        config: &LyricsConfig,
        source: Box<dyn LyricsSource>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let cache = config.enabled.then(|| config.cache.clone()).flatten();
        Self {
            enabled: config.enabled,
            source,
            store: LyricsStore::new(cache, clock.clone()),
            retry: Mutex::new((
                Tries::new("Lyrics", "LRCLIB refused").quietly(),
                Backoff::new(0.0, ERROR_RETRY_S, ERROR_CAP_S),
            )),
            clock,
            busy: AtomicBool::new(false),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// False while backing off after an error, or while a lookup is running: do not start one.
    fn ready(&self) -> bool {
        !self.busy.load(Ordering::SeqCst) && {
            let retry = self.retry();
            retry.0.due(&retry.1, self.clock.mono())
        }
    }

    fn retry(&self) -> std::sync::MutexGuard<'_, (Tries, Backoff)> {
        self.retry.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why the last lookup failed (the Status page), while it is the last word.
    pub fn trouble(&self) -> Option<String> {
        self.retry().0.text()
    }

    /// What the cache knows of a track, or whether it may be asked for now. Never asks the network
    /// and never waits: what is known is told also during a lookup or a backoff.
    pub fn look(&self, track: &TrackId) -> Look {
        if !self.enabled || track.title.is_empty() {
            return Look::Known(None);
        }
        match self.store.get(&track.key()) {
            (true, lines) => Look::Known(lines),
            _ if self.ready() => Look::Ask,
            _ => Look::Wait,
        }
    }

    pub fn lookup(&self, track: &TrackId) -> (bool, Option<Vec<Line>>) {
        match self.look(track) {
            Look::Known(lines) => return (true, lines),
            Look::Wait => return (false, None),
            Look::Ask => {}
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return (false, None);
        }
        let _busy = Busy(&self.busy);
        // network, bad JSON, a reply that is too big: not cached
        let found = self.source.find(track).map_err(Failure::new);
        let mono = self.clock.mono();
        let found = {
            let (tries, backoff) = &mut *self.retry();
            tries.settle("lookups", backoff, mono, found)
        };
        match found {
            Some(lines) => {
                self.store.put(&track.key(), lines.clone());
                (true, lines)
            }
            None => (false, None),
        }
    }
}

// ---- the feed ------------------------------------------------------------------------------------

type Resolved = (bool, Option<Vec<Line>>);

struct Job {
    key: String,
    done: Receiver<Resolved>,
}

/// The line of lyrics being sung and the next one, sent when the line changes.
///
/// The board is dumb: it shows what it is given. The position comes from the media feed's last
/// *sent* message plus the time since (the player is only read every second or two), so lines
/// change within `PERIOD` of when they should. Only runs when `[media] lyrics = true`; with it off
/// the capability is not advertised and nothing here touches the network. The lookup runs on a
/// worker of its own, one at a time, so a read never waits for it.
pub struct LyricsFeed {
    lyrics: Arc<Lyrics>,
    sent: MediaSent,
    /// This machine can read what is playing (the `media` capability).
    media: bool,
    now: Arc<dyn Fn() -> Instant + Send + Sync>,
    key: Option<String>,
    /// Of the current track; empty: none (yet).
    lines: Vec<Line>,
    resolved: bool,
    job: Option<Job>,
}

impl LyricsFeed {
    pub fn new(lyrics: Arc<Lyrics>, sent: MediaSent, media: bool) -> Self {
        Self::with_clock(lyrics, sent, media, Arc::new(Instant::now))
    }

    pub fn with_clock(
        lyrics: Arc<Lyrics>,
        sent: MediaSent,
        media: bool,
        now: Arc<dyn Fn() -> Instant + Send + Sync>,
    ) -> Self {
        Self {
            lyrics,
            sent,
            media,
            now,
            key: None,
            lines: Vec::new(),
            resolved: false,
            job: None,
        }
    }

    /// Starts the lookup on the runtime's blocking pool (the web door needs its runtime), or on a
    /// thread of its own where there is none (tests).
    fn start(&mut self, track: TrackId, key: String) {
        let (tx, done) = mpsc::channel();
        let lyrics = self.lyrics.clone();
        let work = move || {
            let result = catch_unwind(AssertUnwindSafe(|| lyrics.lookup(&track)));
            let _ = tx.send(result.unwrap_or((false, None)));
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn_blocking(work);
            }
            Err(_) => {
                std::thread::spawn(work);
            }
        }
        self.job = Some(Job { key, done });
    }
}

impl Feed for LyricsFeed {
    fn name(&self) -> &'static str {
        "lyrics"
    }

    fn label(&self) -> &'static str {
        "Lyrics"
    }

    fn policy(&self) -> Policy {
        Policy {
            steady: true,
            ..Policy::new(PERIOD)
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        if self.lyrics.enabled() && self.media {
            vec!["media.lyrics"]
        } else {
            Vec::new()
        }
    }

    fn begin(&mut self, _welcome: &Welcome) {
        self.key = None;
        self.lines.clear();
        self.resolved = false;
    }

    fn round(&mut self, _round: &Round) -> Result<Reading, String> {
        let sent = self.sent.get();
        let track = sent.as_ref().and_then(|s| {
            let (title, artist) = (s.title.as_deref()?, s.artist.as_deref()?);
            (!title.is_empty() && !artist.is_empty()).then(|| {
                TrackId::new(
                    artist,
                    title,
                    s.album.as_deref().unwrap_or(""),
                    s.duration_s,
                )
            })
        });
        let key = track.as_ref().map(TrackId::key);
        if key != self.key {
            // a new track: nothing known about it yet
            self.key = key.clone();
            self.lines.clear();
            self.resolved = false;
        }
        if let Some(job) = &self.job {
            let answer = match job.done.try_recv() {
                Ok(answer) => Some(answer),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some((false, None)),
            };
            if let Some((resolved, lines)) = answer {
                let job = self.job.take();
                if job.is_some_and(|j| Some(&j.key) == self.key.as_ref()) {
                    self.resolved = resolved;
                    self.lines = lines.unwrap_or_default();
                }
            }
        }
        if let (Some(track), Some(key)) = (track, key)
            && !self.resolved
        {
            // What the cache knows is shown at once, whatever else the service is doing: the
            // network lookup (one at a time, and not during a backoff) is only for what it lacks.
            match self.lyrics.look(&track) {
                Look::Known(lines) => {
                    self.resolved = true;
                    self.lines = lines.unwrap_or_default();
                    self.job = None;
                }
                Look::Ask if self.job.is_none() => self.start(track, key),
                Look::Ask | Look::Wait => {}
            }
        }
        let (mut line, mut next) = (String::new(), String::new());
        if let (false, Some(sent)) = (self.lines.is_empty(), &sent) {
            let mut position = sent.position_s as f64;
            if sent.playing {
                position += (self.now)()
                    .saturating_duration_since(sent.at)
                    .as_secs_f64()
                    + HEAD_S;
            }
            let (current, upcoming) = line_at(&self.lines, position);
            // What is sent of a line (the board shows two lines of it at most).
            line = board_slots::fit(&current, board_slots::LYRIC_LINE).to_string();
            next = board_slots::fit(&upcoming, board_slots::LYRIC_LINE).to_string();
        }
        let mut payload = Payload::new();
        payload.insert("line".into(), line.into());
        payload.insert("next".into(), next.into());
        // A lookup's failure matters only while the track playing still waits for its lyrics: a
        // track the cache knows, or silence, has no trouble of its own.
        let waiting = self.key.is_some() && !self.resolved;
        Ok(Reading {
            message: Some(payload),
            trouble: if waiting { self.lyrics.trouble() } else { None },
            ..Reading::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::SentMedia;
    use crate::web::fakes::{FakeClock, FakeWeb};

    const LRC: &str = "[ar:Band]
[ti:Song]
[offset:+0]
[00:01.00]one
[00:03.50]two
[00:05.00][00:09.00]chorus <00:05.20>word
[00:07]
[00:11.123]last
no stamp here
";

    fn l(t: f64, s: &str) -> Line {
        (t, s.to_string())
    }

    #[test]
    fn the_lrc_parser_reads_stamps_choruses_and_word_times() {
        assert_eq!(
            parse_lrc(LRC),
            vec![
                l(1.0, "one"),
                l(3.5, "two"),
                l(5.0, "chorus word"),
                l(7.0, ""),
                l(9.0, "chorus word"),
                l(11.123, "last"),
            ]
        );
    }

    #[test]
    fn the_lrc_offset_and_odd_input() {
        assert_eq!(parse_lrc("[offset:500]\n[00:02.00]a"), vec![l(1.5, "a")]);
        assert_eq!(parse_lrc("[offset:-500]\n[00:02.00]a"), vec![l(2.5, "a")]);
        assert_eq!(parse_lrc("[offset:5000]\n[00:02.00]a"), vec![l(0.0, "a")]);
        assert_eq!(parse_lrc("[offset:oops]\n[00:02.5]a"), vec![l(2.5, "a")]);
        assert!(parse_lrc("").is_empty() && parse_lrc("just words").is_empty());
        assert_eq!(
            parse_lrc("[00:01.50]x\n[00:01.5]y"),
            vec![l(1.5, "x"), l(1.5, "y")],
            "the same time keeps the order"
        );
        // too many digits is not a stamp; colon and dot both separate the fraction
        assert!(parse_lrc("[00:01.1234]x").is_empty());
        assert_eq!(parse_lrc("[01:02:50]x"), vec![l(62.5, "x")]);
        assert_eq!(
            parse_lrc("[00:01.00]  spaced \u{200b}out  "),
            vec![l(1.0, "spaced out")]
        );
        let long = &parse_lrc(&format!("[00:01.00]{}", "é".repeat(500)))[0].1;
        assert!(long.len() <= MAX_LINE_BYTES && !long.is_empty());
        let many: String = (0..5000)
            .map(|i| format!("[00:{:02}.00]x\n", i % 60))
            .collect();
        assert_eq!(parse_lrc(&many).len(), MAX_LINES);
        // carriage returns alone separate lines too
        assert_eq!(
            parse_lrc("[00:01.00]a\r[00:02.00]b"),
            vec![l(1.0, "a"), l(2.0, "b")]
        );
    }

    #[test]
    fn line_at_follows_the_position() {
        let lines = parse_lrc(LRC);
        let at = |p| line_at(&lines, p);
        assert_eq!(at(0.0), ("".into(), "one".into()));
        assert_eq!(at(1.0), ("one".into(), "two".into()));
        // the empty line is skipped as "next"
        assert_eq!(at(6.0), ("chorus word".into(), "chorus word".into()));
        assert_eq!(at(7.5), ("".into(), "chorus word".into()));
        assert_eq!(at(999.0), ("last".into(), "".into()));
    }

    fn store_at(path: &Path, clock: &Arc<FakeClock>) -> LyricsStore {
        LyricsStore::new(Some(path.to_path_buf()), clock.clone())
    }

    #[test]
    fn the_store_is_lru_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.json");
        let clock = FakeClock::at(1000.0);
        let store = store_at(&path, &clock);
        for i in 0..MAX_TRACKS {
            clock.advance_wall(4000.0); // the use time is only refreshed hourly
            store.put(&format!("k{i}"), Some(vec![l(1.0, &i.to_string())]));
        }
        clock.advance_wall(4000.0);
        assert!(store.get("k0").0, "k0 was used last: it survives...");
        clock.advance_wall(4000.0);
        store.put("new", None);
        assert_eq!(store.len(), MAX_TRACKS);
        assert!(!store.get("k1").0, "...and k1, the oldest unused, went");
        let again = store_at(&path, &clock);
        assert_eq!(again.get("new"), (true, None), "a miss is remembered too");
        assert_eq!(again.get("k0"), (true, Some(vec![l(1.0, "0")])));
    }

    #[test]
    fn the_cache_file_stays_small_and_loads_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.json");
        let clock = FakeClock::at(1000.0);
        let store = store_at(&path, &clock);
        let long: Vec<Line> = (0..MAX_LINES)
            .map(|i| l(i as f64, &"\"x".repeat(MAX_LINE_BYTES / 2)))
            .collect();
        for i in 0..40 {
            clock.advance_wall(1.0);
            store.put(&format!("k{i}"), Some(long.clone()));
        }
        assert!(std::fs::metadata(&path).unwrap().len() <= MAX_CACHE_BYTES as u64);
        let again = store_at(&path, &clock);
        assert!(again.len() > 5, "{}", again.len());
        assert_eq!(again.get("k39"), (true, Some(long)), "the newest stays");
        assert!(!again.get("k0").0);
        // A file from before this limit: not read, and replaced by the next save.
        std::fs::write(&path, vec![b' '; MAX_CACHE_BYTES + 1]).unwrap();
        let fresh = store_at(&path, &clock);
        assert!(fresh.is_empty());
        fresh.put("new", None);
        assert!(std::fs::metadata(&path).unwrap().len() < 200);
    }

    #[test]
    fn a_reply_made_to_be_large_is_cut_to_a_song() {
        let stamps = "[00:01.00]".repeat(50_000);
        assert_eq!(parse_lrc(&format!("{stamps}x")).len(), MAX_LINES);
    }

    #[test]
    fn the_store_expires_misses_and_survives_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::at(0.0);
        let store = store_at(&dir.path().join("c.json"), &clock);
        store.put("a", None);
        store.put("b", Some(vec![l(1.0, "x")]));
        clock.set(MISS_TTL_S + 1.0);
        assert_eq!(store.get("a"), (false, None));
        assert!(store.get("b").0);
        clock.set(FOUND_TTL_S + 1.0);
        assert_eq!(store.get("b"), (false, None));
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "{not json").unwrap();
        assert!(store_at(&bad, &clock).is_empty());
    }

    #[test]
    fn the_store_reads_the_python_companions_file_and_filters_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lyrics.json");
        // the shape lyrics.py writes; the first track also has bad times and a third pair too many
        std::fs::write(
            &path,
            r#"{"v":1,"tracks":{
                "one":{"at":20,"used":20,"lines":[[-1,"neg"],[2,"second"],[1,"good"],[3,5],[4]]},
                "gone":{"at":20,"used":20,"lines":"nope"},
                "none":{"at":20,"used":20,"lines":null},
                "bad":{"at":"x","used":20,"lines":null}}}"#,
        )
        .unwrap();
        let clock = FakeClock::at(21.0);
        let store = store_at(&path, &clock);
        assert_eq!(store.len(), 2);
        assert_eq!(
            store.get("one"),
            (true, Some(vec![l(1.0, "good"), l(2.0, "second")]))
        );
        assert_eq!(store.get("none"), (true, None));
        std::fs::write(&path, r#"{"v":2,"tracks":{}}"#).unwrap();
        assert!(
            store_at(&path, &clock).is_empty(),
            "another version is not read"
        );
        // what is written is what Python reads: v, tracks, at, used, lines as [t, text] pairs
        store.put("two", Some(vec![l(1.5, "x")]));
        let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["v"], json!(1));
        assert_eq!(written["tracks"]["two"]["lines"], json!([[1.5, "x"]]));
        assert_eq!(written["tracks"]["none"]["lines"], Value::Null);
    }

    #[test]
    fn cached_lines_are_cleaned_when_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lyrics.json");
        let long = "x".repeat(MAX_LINE_BYTES * 3);
        let file = json!({"v": 1, "tracks": {"k": {"at": 1, "used": 1,
            "lines": [[1.0, "a\u{1b}[31mred\r\n"], [2.0, long]]}}});
        std::fs::write(&path, file.to_string()).unwrap();
        let store = store_at(&path, &FakeClock::at(2.0));
        let (known, lines) = store.get("k");
        let lines = lines.unwrap();
        assert!(known);
        assert_eq!(lines[0].1, "a[31mred");
        assert_eq!(lines[1].1.len(), MAX_LINE_BYTES);
    }

    #[test]
    fn a_linked_cache_file_is_refused() {
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let real = dir.path().join("real.json");
            std::fs::write(
                &real,
                r#"{"v":1,"tracks":{"k":{"at":1,"used":1,"lines":null}}}"#,
            )
            .unwrap();
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(store_at(&link, &FakeClock::at(2.0)).is_empty());
            let store = store_at(&link, &FakeClock::at(2.0));
            store.put("x", None);
            assert!(!std::fs::read_to_string(&real).unwrap().contains("\"x\""));
        }
    }

    fn json_body(v: Value) -> Result<Vec<u8>, WebError> {
        Ok(v.to_string().into_bytes())
    }

    fn track() -> TrackId {
        TrackId::new("Band", "Song", "Album", 120)
    }

    fn path_of(url: &str) -> String {
        url.split('?')
            .next()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string()
    }

    #[test]
    fn lrclib_asks_get_then_search_and_picks_the_nearest_synced_hit() {
        let web = FakeWeb::new();
        web.queue(Err(WebError::Status(404)));
        web.queue(json_body(json!([
            {"duration": 300, "syncedLyrics": "[00:01.00]far"},
            {"duration": 121, "syncedLyrics": "[00:01.00]near"},
            {"duration": 120, "plainLyrics": "plain only", "syncedLyrics": null},
            {"duration": 120, "instrumental": true, "syncedLyrics": "[00:01.00]no"},
        ])));
        assert_eq!(
            Lrclib::new(web.clone()).find(&track()),
            Ok(Some(vec![l(1.0, "near")]))
        );
        let seen = web.seen.lock().unwrap();
        let paths: Vec<_> = seen.iter().map(|s| path_of(&s.url)).collect();
        assert_eq!(paths, ["get", "search"]);
        assert_eq!(
            seen[0].url,
            "https://lrclib.net/api/get?artist_name=Band&track_name=Song&album_name=Album&duration=120"
        );
        assert_eq!(
            seen[1].url,
            "https://lrclib.net/api/search?artist_name=Band&track_name=Song"
        );
        let ua = &seen[0].headers;
        assert_eq!(ua.len(), 1, "a user agent and nothing else");
        assert!(ua[0].0 == "User-Agent" && ua[0].1.starts_with("Bureau desk display"));
        assert!(!ua[0].1.contains("github"));
        assert_eq!(seen[0].max_bytes, MAX_REPLY_BYTES);
    }

    #[test]
    fn lrclib_get_hit_and_no_album() {
        let web = FakeWeb::new();
        web.always(json_body(json!({"syncedLyrics": "[00:02.00]hi"})));
        assert_eq!(
            Lrclib::new(web.clone()).find(&track()),
            Ok(Some(vec![l(2.0, "hi")]))
        );
        assert_eq!(web.calls(), 1, "an exact hit needs no search");
        let web = FakeWeb::new();
        web.always(json_body(
            json!([{"duration": 120, "syncedLyrics": "[00:02.00]hi"}]),
        ));
        let no_album = TrackId::new("Band", "Song", "", 0);
        assert_eq!(
            Lrclib::new(web.clone()).find(&no_album),
            Ok(Some(vec![l(2.0, "hi")]))
        );
        assert_eq!(
            path_of(&web.urls()[0]),
            "search",
            "no album: straight to the search"
        );
        // no length known: any hit will do, and the search says no duration
        assert_eq!(web.urls().len(), 1);
    }

    #[test]
    fn lrclib_nothing_synced_and_errors() {
        let web = FakeWeb::new();
        web.always(json_body(
            json!({"instrumental": true, "syncedLyrics": null}),
        ));
        // no synced get hit: the search gets the same reply, which is not a list
        assert_eq!(Lrclib::new(web).find(&track()), Ok(None));
        let web = FakeWeb::new();
        web.always(Err(WebError::Status(404)));
        assert_eq!(Lrclib::new(web).find(&track()), Ok(None));
        let web = FakeWeb::new();
        web.always(Err(WebError::Status(500)));
        assert_eq!(Lrclib::new(web).find(&track()), Err("HTTP 500".to_string()));
        let web = FakeWeb::new();
        web.always(Ok(b"<html>".to_vec()));
        assert!(Lrclib::new(web).find(&track()).is_err());
        // a synced record whose lines are all blank is no lyrics either
        let web = FakeWeb::new();
        web.always(json_body(json!({"syncedLyrics": "[00:01.00]\n[00:02.00]"})));
        assert_eq!(Lrclib::new(web).find(&track()), Ok(None));
    }

    struct Source {
        calls: Mutex<Vec<TrackId>>,
        fail: Mutex<bool>,
    }

    impl LyricsSource for Arc<Source> {
        fn find(&self, track: &TrackId) -> Result<Option<Vec<Line>>, String> {
            self.calls.lock().unwrap().push(track.clone());
            if *self.fail.lock().unwrap() {
                return Err("down".into());
            }
            Ok((track.title == "Song").then(|| vec![l(1.0, "x")]))
        }
    }

    fn source() -> Arc<Source> {
        Arc::new(Source {
            calls: Mutex::default(),
            fail: Mutex::new(true),
        })
    }

    fn lyrics_with(source: &Arc<Source>, clock: &Arc<FakeClock>, cache: Option<PathBuf>) -> Lyrics {
        Lyrics::new(
            &LyricsConfig {
                enabled: true,
                cache,
            },
            Box::new(source.clone()),
            clock.clone(),
        )
    }

    #[test]
    fn the_service_caches_and_backs_off() {
        let dir = tempfile::tempdir().unwrap();
        let (src, clock) = (source(), FakeClock::at(1.0e9));
        let svc = lyrics_with(&src, &clock, Some(dir.path().join("c.json")));
        let calls = || src.calls.lock().unwrap().len();
        assert_eq!(svc.lookup(&track()), (false, None));
        assert_eq!(calls(), 1);
        assert!(!svc.ready());
        assert_eq!(svc.lookup(&track()), (false, None));
        assert_eq!(calls(), 1, "backing off: no request");
        clock.advance(ERROR_RETRY_S + 1.0);
        *src.fail.lock().unwrap() = false;
        assert_eq!(svc.lookup(&track()), (true, Some(vec![l(1.0, "x")])));
        assert_eq!(svc.lookup(&track()), (true, Some(vec![l(1.0, "x")])));
        assert_eq!(calls(), 2, "from the cache");
        let other = TrackId::new("Band", "Other", "", 10);
        assert_eq!(svc.lookup(&other), (true, None), "a miss is cached");
        assert_eq!(svc.lookup(&other), (true, None));
        assert_eq!(calls(), 3);
        assert!(dir.path().join("c.json").exists());
    }

    #[test]
    fn off_the_service_never_asks_and_the_config_reads_only_true() {
        let (src, clock) = (source(), FakeClock::at(0.0));
        let off = Lyrics::new(&LyricsConfig::default(), Box::new(src.clone()), clock);
        assert!(!off.enabled());
        assert_eq!(off.lookup(&track()), (true, None));
        assert!(src.calls.lock().unwrap().is_empty());

        let dir = Path::new("/cfg");
        let cfg = |text: &str| {
            let table: toml::Table = text.parse().unwrap();
            let section = bureau_core::config::media::read(&table, &mut Vec::new());
            LyricsConfig::from_section(section, dir)
        };
        assert_eq!(cfg(""), LyricsConfig::default());
        assert!(!cfg("[media]\nlyrics = \"yes\"").enabled);
        assert!(!cfg("[media]\nlyrics = false").enabled);
        assert!(!cfg("[media]\nlyrics = 1").enabled);
        assert_eq!(
            cfg("[media]\nlyrics = true"),
            LyricsConfig {
                enabled: true,
                cache: Some(dir.join("lyrics-cache.json"))
            }
        );
    }

    // ---- the feed ---------------------------------------------------------------------------

    struct Fixed(Mutex<Vec<TrackId>>, Option<Vec<Line>>);

    impl LyricsSource for Arc<Fixed> {
        fn find(&self, track: &TrackId) -> Result<Option<Vec<Line>>, String> {
            self.0.lock().unwrap().push(track.clone());
            Ok(self.1.clone())
        }
    }

    struct Rig {
        feed: LyricsFeed,
        sent: MediaSent,
        asked: Arc<Fixed>,
        base: Instant,
        offset: Arc<Mutex<f64>>,
    }

    fn rig(lines: Vec<Line>) -> Rig {
        let asked = Arc::new(Fixed(Mutex::default(), Some(lines)));
        let lyrics = Arc::new(Lyrics::new(
            &LyricsConfig {
                enabled: true,
                cache: None,
            },
            Box::new(asked.clone()),
            FakeClock::at(1.0e9),
        ));
        let (base, offset) = (Instant::now(), Arc::new(Mutex::new(0.0)));
        let moved = offset.clone();
        let now: Arc<dyn Fn() -> Instant + Send + Sync> =
            Arc::new(move || base + Duration::from_secs_f64(*moved.lock().unwrap()));
        let sent = MediaSent::default();
        let feed = LyricsFeed::with_clock(lyrics, sent.clone(), true, now);
        Rig {
            feed,
            sent,
            asked,
            base,
            offset,
        }
    }

    impl Rig {
        fn say(&self, title: &str, position_s: i64, playing: bool) {
            self.sent.set(Some(SentMedia {
                title: Some(title.into()),
                artist: Some("Band".into()),
                album: Some("Album".into()),
                duration_s: 120,
                position_s,
                playing,
                at: self.base,
            }));
        }
        fn move_on(&self, secs: f64) {
            *self.offset.lock().unwrap() += secs;
        }
        fn read(&mut self) -> (String, String) {
            let p = self
                .feed
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap();
            (
                p["line"].as_str().unwrap().into(),
                p["next"].as_str().unwrap().into(),
            )
        }
        /// Reads until the lookup's answer is in (the worker is a thread).
        fn read_until(&mut self, want: (&str, &str)) {
            for _ in 0..200 {
                let got = self.read();
                if got == (want.0.to_string(), want.1.to_string()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("never read {want:?}, last {:?}", self.read());
        }
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn the_feed_sends_the_line_when_it_changes_and_waits_for_the_media_message() {
        let mut r = rig(parse_lrc("[00:02.00]one\n[00:04.00]two\n[00:06.00]three"));
        assert_eq!(r.feed.capabilities(), vec!["media.lyrics"]);
        assert_eq!(r.feed.policy().period, Duration::from_millis(250));
        assert!(r.feed.policy().steady && !r.feed.policy().always);

        // nothing is known until the board has the track: no lookup either
        assert_eq!(r.read(), pair("", ""));
        assert!(r.asked.0.lock().unwrap().is_empty());
        r.say("Song", 0, true);
        r.read_until(("", "one")); // before the first line: it is the next one
        assert_eq!(
            r.asked.0.lock().unwrap().as_slice(),
            &[TrackId::new("Band", "Song", "Album", 120)]
        );
        r.move_on(1.6); // 0.5 s head + 1.6 s -> 2.1 s
        assert_eq!(r.read(), pair("one", "two"));
        r.move_on(4.0);
        assert_eq!(r.read(), pair("three", ""));
        r.say("Song", 0, false); // paused at 0: the line holds
        r.move_on(100.0);
        assert_eq!(r.read(), pair("", "one"));
        assert_eq!(
            r.asked.0.lock().unwrap().len(),
            1,
            "asked once for the track"
        );
    }

    #[test]
    fn a_new_track_resets_the_lines_until_its_own_arrive() {
        let mut r = rig(parse_lrc("[00:00.00]now\n[00:50.00]later"));
        r.say("Song", 0, false);
        r.read_until(("now", "later"));
        r.say("Other", 60, false);
        // the lookup for "Other" is on its way: until it answers the board gets blanks
        assert_eq!(r.read(), pair("", ""));
        r.read_until(("later", ""));
        let asked = r.asked.0.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[1].title, "Other");
    }

    #[test]
    fn nothing_sent_means_nothing_to_follow_and_begin_forgets() {
        let mut r = rig(parse_lrc("[00:00.00]now"));
        r.say("Song", 0, false);
        r.read_until(("now", ""));
        r.sent.set(None); // a new session: the media feed has sent nothing yet
        assert_eq!(r.read(), pair("", ""));
        r.say("Song", 0, false);
        r.feed.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        // the cached answer is used at once
        r.read_until(("now", ""));
        // no title or artist: no track
        r.sent.set(Some(SentMedia {
            title: Some("Song".into()),
            artist: None,
            album: None,
            duration_s: 0,
            position_s: 0,
            playing: false,
            at: r.base,
        }));
        assert_eq!(r.read(), pair("", ""));
    }

    #[test]
    fn a_long_line_is_cut_to_what_the_board_takes() {
        let mut r = rig(parse_lrc(&format!("[00:00.00]{}", "é".repeat(100))));
        r.say("Song", 0, false);
        let want = "é".repeat(75);
        for _ in 0..200 {
            let (line, _) = r.read();
            if !line.is_empty() {
                assert_eq!(line, want);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no line");
    }

    /// A source that waits at the gate for each lookup, and notes how many ran at once.
    struct Slow {
        asked: Mutex<Vec<String>>,
        active: std::sync::atomic::AtomicU32,
        most: std::sync::atomic::AtomicU32,
        gate: Mutex<mpsc::Receiver<()>>,
    }

    impl LyricsSource for Arc<Slow> {
        fn find(&self, track: &TrackId) -> Result<Option<Vec<Line>>, String> {
            self.asked.lock().unwrap().push(track.title.clone());
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            let _ = self
                .gate
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
            self.active.fetch_sub(1, Ordering::SeqCst);
            Ok(Some(vec![l(0.0, &format!("words of {}", track.title))]))
        }
    }

    #[test]
    fn one_lookup_runs_at_a_time_whatever_feed_asks_and_a_late_answer_is_not_the_new_tracks() {
        let (open, gate) = mpsc::channel();
        let slow = Arc::new(Slow {
            asked: Mutex::default(),
            active: Default::default(),
            most: Default::default(),
            gate: Mutex::new(gate),
        });
        let lyrics = Arc::new(Lyrics::new(
            &LyricsConfig {
                enabled: true,
                cache: None,
            },
            Box::new(slow.clone()),
            FakeClock::at(1.0e9),
        ));
        let sent = MediaSent::default();
        let base = Instant::now();
        let say = |title: &str| {
            sent.set(Some(SentMedia {
                title: Some(title.into()),
                artist: Some("Band".into()),
                album: None,
                duration_s: 0,
                position_s: 0,
                playing: false,
                at: base,
            }));
        };
        let wait = |done: &mut dyn FnMut() -> bool| {
            for _ in 0..300 {
                if done() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("never happened");
        };
        let line = |p: Option<Payload>| p.unwrap()["line"].as_str().unwrap().to_string();

        let mut first = LyricsFeed::new(lyrics.clone(), sent.clone(), true);
        say("A");
        first
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap(); // A's lookup starts and waits at the gate
        wait(&mut || slow.asked.lock().unwrap().len() == 1);
        // A session restart makes a second feed over the same service, for another track: it
        // must wait for A's lookup, not start its own beside it.
        let mut second = LyricsFeed::new(lyrics.clone(), sent.clone(), true);
        say("B");
        for _ in 0..5 {
            second
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap();
            first
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(slow.asked.lock().unwrap().as_slice(), ["A"]);
        assert!(!lyrics.ready(), "busy: no lookup is started");
        // A finishes. Its words are not B's: the first feed drops them, then asks for B.
        open.send(()).unwrap();
        wait(&mut || lyrics.ready());
        assert_eq!(
            line(
                first
                    .round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
            ),
            ""
        );
        wait(&mut || {
            first
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap();
            slow.asked.lock().unwrap().len() == 2
        });
        open.send(()).unwrap();
        wait(&mut || {
            line(
                first
                    .round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap(),
            ) == "words of B"
        });
        assert_eq!(slow.asked.lock().unwrap().as_slice(), ["A", "B"]);
        assert_eq!(slow.most.load(Ordering::SeqCst), 1, "never two at once");
        // the second feed finds B in the cache and asks nobody
        wait(&mut || {
            line(
                second
                    .round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap(),
            ) == "words of B"
        });
        assert_eq!(slow.asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_title_that_is_the_number_zero_is_asked_for() {
        let web = FakeWeb::new();
        web.always(Err(WebError::Status(404)));
        let zero = TrackId::new("0", "0", "", 0);
        assert_eq!(Lrclib::new(web.clone()).find(&zero), Ok(None));
        assert_eq!(
            web.urls(),
            ["https://lrclib.net/api/search?artist_name=0&track_name=0"]
        );
    }

    #[test]
    fn the_capability_needs_the_setting_and_a_media_player() {
        let off = Arc::new(Lyrics::new(
            &LyricsConfig::default(),
            Box::new(source()),
            FakeClock::at(0.0),
        ));
        let none = LyricsFeed::new(off, MediaSent::default(), true);
        assert!(none.capabilities().is_empty());
        let on = rig(vec![]);
        let no_media = LyricsFeed::new(on.feed.lyrics.clone(), MediaSent::default(), false);
        assert!(
            no_media.capabilities().is_empty(),
            "no media here: no lyrics either"
        );
    }

    #[test]
    fn lyrics_already_known_show_during_a_backoff_and_during_another_lookup() {
        let src = source();
        let clock = FakeClock::at(1.0e9);
        let lyrics = Arc::new(lyrics_with(&src, &clock, None));
        *src.fail.lock().unwrap() = false;
        assert!(lyrics.lookup(&track()).0, "Song is cached");
        // another track fails: the service backs off
        *src.fail.lock().unwrap() = true;
        assert!(!lyrics.lookup(&TrackId::new("Band", "Other", "", 10)).0);
        assert!(!lyrics.ready());
        let calls = src.calls.lock().unwrap().len();

        let sent = MediaSent::default();
        sent.set(Some(SentMedia {
            title: Some("Song".into()),
            artist: Some("Band".into()),
            album: Some("Album".into()),
            duration_s: 120,
            position_s: 0,
            playing: false,
            at: Instant::now(),
        }));
        let mut feed = LyricsFeed::new(lyrics.clone(), sent.clone(), true);
        let reading = feed.round(&bureau_core::feed::Round::default()).unwrap();
        assert_eq!(
            reading.message.unwrap()["next"],
            json!("x"),
            "the first read, in the backoff"
        );
        assert!(
            lyrics.trouble().is_some(),
            "the other track's lookup failed"
        );
        assert_eq!(
            reading.trouble, None,
            "but the track playing has its lyrics"
        );
        assert_eq!(src.calls.lock().unwrap().len(), calls, "nothing was asked");

        // The same while another lookup is running (the service is busy).
        let busy = Busy(&lyrics.busy);
        lyrics.busy.store(true, Ordering::SeqCst);
        let mut second = LyricsFeed::new(lyrics.clone(), sent, true);
        assert_eq!(
            second
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap()["next"],
            json!("x")
        );
        drop(busy);
    }

    #[test]
    fn a_failed_lookup_is_tried_again_after_the_backoff() {
        let src = source();
        let clock = FakeClock::at(1.0e9);
        let lyrics = Arc::new(lyrics_with(&src, &clock, None));
        let sent = MediaSent::default();
        let base = Instant::now();
        sent.set(Some(SentMedia {
            title: Some("Song".into()),
            artist: Some("Band".into()),
            album: None,
            duration_s: 0,
            position_s: 0,
            playing: false,
            at: base,
        }));
        let mut feed = LyricsFeed::new(lyrics, sent, true);
        let calls = || src.calls.lock().unwrap().len();
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        for _ in 0..200 {
            if calls() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(calls(), 1);
        std::thread::sleep(Duration::from_millis(100));
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        assert_eq!(calls(), 1, "backing off: no second lookup");
        let waiting = feed.round(&bureau_core::feed::Round::default()).unwrap();
        assert!(waiting.trouble.is_some(), "the track playing still waits");
        clock.advance(ERROR_RETRY_S + 1.0);
        *src.fail.lock().unwrap() = false;
        for _ in 0..200 {
            let p = feed
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap();
            if p["next"] == json!("x") {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the retry never answered");
    }
}
