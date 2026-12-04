//! GitHub for the board's GitHub tab: contribution chart, open work, CI status (github.py).
//!
//! Uses a personal access token (classic or fine-grained, read-only is enough). Everything is
//! about "the person the token belongs to", so no username is needed.
//!
//! Beyond Python, which asked everything afresh every five minutes:
//!
//! - the REST parts (open work, CI) are asked with `If-None-Match`; a `304` costs no quota and
//!   keeps the value held (the GraphQL contribution chart cannot be conditional);
//! - the rate-limit headers are read from every reply: with nothing left (or after a `429`, or
//!   a `403` that says when to retry or whose body names the secondary rate limit) nothing more
//!   is asked until the limit resets, and the last good values keep showing; any other `403`
//!   (one repository the token can't read) fails only that part;
//! - a part read less than a minute ago is not asked again (`FRESH_S`): a board that reconnects
//!   in a burst gets the held values, not a round of requests each time;
//! - a `401` means the token is refused: the feed stops asking until the companion restarts,
//!   with one log line, never a retry every round.
//!
//! The GitHub tab's overview and repository pages (`repos`, `minutes`; `repos.rs`): per listed
//! repository one GraphQL query (pull requests that need the user, label counts, release, last
//! commit; no ETag, a POST) and the latest workflow runs (a GET, with ETag), about every five
//! minutes; the month's Actions minutes about once an hour. A repository that can't be read goes
//! out with its id and name only. What the board names back (`pr:<id>`) is looked up here in the
//! last message's table and turned into a URL built from the configured repository and the pull
//! request's number, never one that GitHub sent.
//!
//! The token goes in a header to `api.github.com` (the web door refuses it anywhere else) and
//! never in a log line. The parsing functions take plain data and do no I/O.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::feed::{Feed, Payload, Policy};
use bureau_core::secrets::Token;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::lenient::{self, Loose, Obj};
use crate::web::{Clock, Method, WebError, WebGet, WebReply, WebRequest};

pub mod repos;

pub const API: &str = "https://api.github.com";
/// Columns in the board's chart.
pub const WEEKS: usize = 20;
/// Repositories (tiles) on the board.
pub const MAX_REPOS: usize = 6;
/// Rows of the older `ci` list, which a board that predates the overview still draws.
pub const CI_ROWS: usize = 4;
/// Actions minutes are asked this often (they change slowly and the endpoint is a billing one).
const MINUTES_PERIOD_S: f64 = 60.0 * 60.0;
/// A part that fails keeps its last good value this long.
pub const STALE_S: f64 = 60.0 * 60.0;
const MAX_BYTES: usize = 4 << 20;
/// One request's limit (net.py's default is 20 s).
const TIMEOUT: Duration = Duration::from_secs(20);
/// The longest a rate limit holds the feed back, whatever the headers say.
const MAX_HOLD_S: f64 = 60.0 * 60.0;
/// How long a limit with no date holds the feed back (GitHub asks for at least a minute). A
/// `403` whose body says "secondary rate limit" is held the same way; any other `403` (a
/// repository the token may not read) fails only its own part.
const DEFAULT_HOLD_S: f64 = 60.0;
/// A value read less than this long ago is served as it is, without a request.
const FRESH_S: f64 = 60.0;

const QUERY: &str = "query {
  viewer {
    login
    contributionsCollection {
      contributionCalendar {
        totalContributions
        weeks { contributionDays { contributionCount contributionLevel } }
      }
    }
  }
}
";

/// What each count on the board searches for.
pub const SEARCHES: [(&str, &str); 3] = [
    ("prs", "is:open is:pr author:@me"),
    ("reviews", "is:open is:pr review-requested:@me"),
    ("issues", "is:open is:issue assignee:@me"),
];

/// The `[github]` section of config.toml and the token.
#[derive(Debug, Clone)]
pub struct GithubConfig {
    pub token: Token,
    /// "owner/name", in the order of the board's tiles (at most `MAX_REPOS`).
    pub repos: Vec<String>,
    /// Send the year's contributions (the chart's weeks, total and streak).
    pub show_contributions: bool,
    /// "owner/name" of the repository that publishes the board's firmware ("" = none).
    pub firmware_repo: String,
    /// The plan's included Actions minutes, which no API returns.
    pub actions_included_minutes: Option<u32>,
    /// Whose Actions minutes to read ("" = the owner of the first listed repository).
    pub minutes_owner: String,
    /// Read each repository in full (the overview and repository pages), not only its CI.
    pub detail: bool,
    /// Show the month's Actions minutes. Off unless asked for: it needs a classic token and
    /// costs an hourly account lookup and billing request.
    pub minutes: bool,
}

impl Default for GithubConfig {
    fn default() -> Self {
        Self {
            token: Token::new(""),
            repos: Vec::new(),
            show_contributions: true,
            firmware_repo: String::new(),
            actions_included_minutes: None,
            minutes_owner: String::new(),
            detail: false,
            minutes: false,
        }
    }
}

impl GithubConfig {
    /// The `[github]` section (the token comes from the keychain or the environment, passed in).
    /// Without the section there is nothing (and the token is never asked for, as in Python).
    pub fn from_table(
        rest: &toml::Table,
        token: impl FnOnce() -> Token,
        notes: &mut Vec<String>,
    ) -> Self {
        let Some(section) = rest.get("github") else {
            return Self::default();
        };
        let token = token();
        if token.is_empty() {
            notes.push(
                "[github] is set but there is no token; run `bureau set-github-token`".into(),
            );
        }
        let repos = section
            .get("repos")
            .and_then(toml::Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|r| r.as_str().map_or_else(|| r.to_string(), str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let text = |key: &str| {
            section
                .get(key)
                .and_then(toml::Value::as_str)
                .map(|s| s.trim().to_owned())
        };
        // Empty means the `[updates]` repository, which is where the firmware comes from.
        let firmware_repo = text("firmware_repo")
            .filter(|s| !s.is_empty())
            .or_else(|| {
                rest.get("updates")
                    .and_then(|u| u.get("repo"))
                    .and_then(toml::Value::as_str)
                    .map(|s| s.trim().to_owned())
            })
            .unwrap_or_default();
        let included = section
            .get("actions_included_minutes")
            .and_then(toml::Value::as_integer)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n <= 1_000_000_000);
        Self {
            token,
            repos,
            show_contributions: section
                .get("show_contributions")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true),
            firmware_repo,
            actions_included_minutes: included,
            minutes_owner: text("minutes_owner").unwrap_or_default(),
            detail: true,
            minutes: section
                .get("minutes")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
        }
    }
}

// ---- parsing -----------------------------------------------------------------------------------

/// What the GraphQL reply says about the user's contributions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contributions {
    pub user: String,
    pub total: i64,
    pub streak: u32,
    /// The last 20 weeks, oldest first, one digit 0-4 per day (how dark the square is). The
    /// current week is shorter.
    pub weeks: Vec<String>,
}

fn level(name: Option<&str>) -> char {
    match name {
        Some("FIRST_QUARTILE") => '1',
        Some("SECOND_QUARTILE") => '2',
        Some("THIRD_QUARTILE") => '3',
        Some("FOURTH_QUARTILE") => '4',
        _ => '0', // NONE, and anything GitHub adds later
    }
}

/// The GraphQL reply, read as far as the chart uses it (`lenient`).
#[derive(Debug, Default, Deserialize)]
pub struct GraphqlReply {
    #[serde(default)]
    data: Obj<GraphqlData>,
    #[serde(default, deserialize_with = "lenient::list")]
    errors: Vec<Option<GraphqlError>>,
}

#[derive(Debug, Default, Deserialize)]
struct GraphqlData {
    #[serde(default)]
    viewer: Obj<Viewer>,
}

#[derive(Debug, Default, Deserialize)]
struct GraphqlError {
    #[serde(default)]
    message: Loose,
}

#[derive(Debug, Default, Deserialize)]
struct Viewer {
    #[serde(default)]
    login: Loose,
    #[serde(default, rename = "contributionsCollection")]
    contributions: Obj<Collection>,
}

#[derive(Debug, Default, Deserialize)]
struct Collection {
    #[serde(default, rename = "contributionCalendar")]
    calendar: Obj<Calendar>,
}

#[derive(Debug, Default, Deserialize)]
struct Calendar {
    #[serde(default, rename = "totalContributions")]
    total: Loose,
    #[serde(default, deserialize_with = "lenient::list")]
    weeks: Vec<Option<Week>>,
}

#[derive(Debug, Default, Deserialize)]
struct Week {
    #[serde(
        default,
        rename = "contributionDays",
        deserialize_with = "lenient::list"
    )]
    days: Vec<Option<Day>>,
}

#[derive(Debug, Default, Deserialize)]
struct Day {
    #[serde(default, rename = "contributionCount")]
    count: Loose,
    #[serde(default, rename = "contributionLevel")]
    level: Loose,
}

/// GraphQL reply -> contributions. An error when the reply has no calendar (a 200 with an
/// `errors` body: rate limit, SAML): unknown must not turn into zeros.
pub fn parse_contributions(data: &GraphqlReply) -> Result<Contributions, String> {
    let Some(viewer) = data.data.get().and_then(|d| d.viewer.get()) else {
        let first = data
            .errors
            .first()
            .and_then(Option::as_ref)
            .and_then(|e| e.message.as_str())
            .map(|m| printable(&m.chars().take(80).collect::<String>(), 320));
        return Err(match first {
            Some(m) => format!("GitHub sent no contributions ({m})"),
            None => "GitHub sent no contributions".into(),
        });
    };
    let cal = viewer
        .contributions
        .get()
        .and_then(|c| c.calendar.get())
        .filter(|c| c.total.is_present())
        .ok_or("GitHub sent no contribution calendar")?;
    // A day that isn't an object counts as a day with nothing (as a missing key does).
    let nothing = Day::default();
    let weeks_of: Vec<Vec<&Day>> = cal
        .weeks
        .iter()
        .map(|w| {
            w.as_ref().map_or_else(Vec::new, |w| {
                w.days
                    .iter()
                    .map(|d| d.as_ref().unwrap_or(&nothing))
                    .collect()
            })
        })
        .collect();

    // Streak: days in a row with a contribution, ending today (or yesterday, so the streak
    // doesn't read 0 every morning before the first commit).
    let mut counts: Vec<i64> = weeks_of.iter().flatten().map(|d| d.count.int()).collect();
    if counts.last() == Some(&0) {
        counts.pop();
    }
    let streak = counts.iter().rev().take_while(|c| **c != 0).count() as u32;

    let start = weeks_of.len().saturating_sub(WEEKS);
    let weeks = weeks_of[start..]
        .iter()
        .map(|days| days.iter().map(|d| level(d.level.as_str())).collect())
        .collect();
    Ok(Contributions {
        user: printable(&login_text(&viewer.login), USER_MAX),
        total: cal.total.int(),
        streak,
        weeks,
    })
}

/// The login as text: a string as it is, anything else as JSON would write it (a number as
/// itself, `null` as "null"), nothing when the key is missing.
fn login_text(login: &Loose) -> String {
    match login {
        Loose::Str(s) => s.clone(),
        Loose::Num(n) => n.to_string(),
        Loose::Bool(b) => b.to_string(),
        Loose::Null => "null".into(),
        Loose::Absent | Loose::Compound { .. } => String::new(),
    }
}

/// A search reply: only the number of matches is used.
#[derive(Debug, Default, Deserialize)]
pub struct SearchReply {
    #[serde(default)]
    total_count: Loose,
}

/// A search reply's `total_count`; an error when it has none (never 0 for unknown).
pub fn total_count(data: &SearchReply) -> Result<u64, String> {
    data.total_count
        .as_u64()
        .ok_or_else(|| "GitHub search sent no total_count".into())
}

/// The latest workflow runs of a repo, newest first (asked for one).
#[derive(Debug, Default, Deserialize)]
pub struct RunsReply {
    #[serde(default, deserialize_with = "lenient::list")]
    workflow_runs: Vec<Option<Run>>,
}

#[derive(Debug, Default, Deserialize)]
struct Run {
    #[serde(default)]
    status: Loose,
    #[serde(default)]
    conclusion: Loose,
}

/// Latest workflow run of a repo -> success | failure | running | unknown.
pub fn parse_ci(data: &RunsReply) -> &'static str {
    let Some(run) = data.workflow_runs.first() else {
        return "unknown";
    };
    // A first entry that isn't an object has no status, so it is not a finished run.
    let default = Run::default();
    let run = run.as_ref().unwrap_or(&default);
    if run.status.as_str() != Some("completed") {
        return "running"; // queued, in_progress, waiting...
    }
    match run.conclusion.as_str() {
        Some("success") => "success",
        Some("failure" | "timed_out" | "startup_failure") => "failure",
        _ => "unknown", // cancelled, skipped, neutral
    }
}

/// The most of a GitHub login the board keeps (PROTOCOL.md `github`: `user`).
const USER_MAX: usize = 39;
/// The most of a repository name the board keeps (PROTOCOL.md `github`: `ci[].repo`).
const REPO_MAX: usize = 31;

/// "owner/name" only: anything else would send the token to some other API path.
/// The one place a pull request's address is made: https://github.com/<owner>/<name>/pull/<n>,
/// from a repository that passes `valid_repo` and a number, and nothing else.
pub fn pr_link(repo: &str, number: u64) -> Option<String> {
    (valid_repo(repo) && number > 0).then(|| format!("https://github.com/{repo}/pull/{number}"))
}

pub fn valid_repo(repo: &str) -> bool {
    let word = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| word(owner) && word(name))
        && !repo.contains("..")
}

/// Python's `urllib.parse.quote` (with its default safe characters): everything but letters,
/// digits and `_.-~/` is %-encoded.
fn quote(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// How long to hold off asking, from a reply's rate-limit headers; None when it says nothing
/// about a limit. `now` is the wall clock (the reset header is a UNIX time).
pub fn hold_for(reply: &WebReply, now: f64) -> Option<f64> {
    let number = |name: &str| {
        reply
            .header(name)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    if reply.status >= 400
        && let Some(wait) = number("retry-after")
    {
        return Some(wait.clamp(1.0, MAX_HOLD_S));
    }
    if reply.header("x-ratelimit-remaining").map(str::trim) == Some("0") {
        return Some(
            number("x-ratelimit-reset")
                .map_or(DEFAULT_HOLD_S, |reset| (reset - now).clamp(1.0, MAX_HOLD_S)),
        );
    }
    (reply.status == 429).then_some(DEFAULT_HOLD_S)
}

/// Whether a reply body is GitHub's "You have exceeded a secondary rate limit" message.
fn says_secondary_limit(body: &[u8]) -> bool {
    String::from_utf8_lossy(&body[..body.len().min(4096)])
        .to_ascii_lowercase()
        .contains("secondary rate limit")
}

// ---- the source --------------------------------------------------------------------------------

/// A reply body read as `T`; an error text when it is not JSON.
fn reply_of<T: serde::de::DeserializeOwned + Default>(body: &[u8]) -> Result<T, String> {
    lenient::from_slice(body).map_err(|_| "GitHub sent a reply that isn't JSON".to_string())
}

/// A part's last good value, and the ETag it came with.
struct Cached {
    value: Value,
    at: f64,
    etag: Option<String>,
}

#[derive(Default)]
struct Inner {
    cache: HashMap<String, Cached>,
    /// The token was refused: no more calls until the companion restarts.
    disabled: bool,
    /// No calls before this `Clock::mono`.
    held_until: f64,
    /// The last message's pull requests: id -> URL (built here, never taken from GitHub).
    /// Board id -> (configured repository, number): the URL is built from these when asked.
    pr_urls: HashMap<String, (String, u64)>,
    /// The month's Actions minutes: when last asked (`Clock::mono`) and what it said.
    minutes: Option<(f64, Option<u64>)>,
}

/// Why a part gave nothing new.
enum Fail {
    /// Not asked: the feed is off or held back by a rate limit.
    Skipped,
    /// A 401.
    Rejected,
    /// Rate limited for this many seconds.
    Limited(f64),
    Other(String),
}

pub struct Github {
    token: Token,
    repos: Vec<String>,
    show_contributions: bool,
    firmware_repo: String,
    included: Option<u32>,
    minutes_owner: String,
    detail: bool,
    minutes_meter: bool,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    warn: WarnBudget,
}

/// `body` with every copy of `secret` replaced by `<token>`; the body itself when it has none.
fn scrub<'a>(body: &'a [u8], secret: &[u8]) -> std::borrow::Cow<'a, [u8]> {
    if secret.is_empty() || !body.windows(secret.len()).any(|w| w == secret) {
        return std::borrow::Cow::Borrowed(body);
    }
    let mut out = Vec::with_capacity(body.len());
    let mut at = 0;
    while at < body.len() {
        if body[at..].starts_with(secret) {
            out.extend_from_slice(b"<token>");
            at += secret.len();
        } else {
            out.push(body[at]);
            at += 1;
        }
    }
    std::borrow::Cow::Owned(out)
}

impl Github {
    /// A repository that isn't "owner/name" is left out with a warning; at most six are kept.
    pub fn new(config: GithubConfig, web: Arc<dyn WebGet>, clock: Arc<dyn Clock>) -> Self {
        let mut repos = Vec::new();
        for repo in config.repos {
            if valid_repo(&repo) {
                repos.push(repo);
            } else {
                tracing::warn!(
                    "github: ignoring repo {:?} (expected owner/name)",
                    printable(&repo, 80)
                );
            }
        }
        repos.truncate(MAX_REPOS);
        Self {
            token: config.token,
            repos,
            show_contributions: config.show_contributions,
            firmware_repo: config.firmware_repo,
            included: config.actions_included_minutes,
            minutes_owner: config.minutes_owner,
            detail: config.detail,
            minutes_meter: config.minutes,
            web,
            clock,
            inner: Mutex::default(),
            warn: WarnBudget::default(),
        }
    }

    /// Whether this source has what it needs: else the board gets no `github`.
    pub fn available(&self) -> bool {
        !self.token.is_empty()
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One request: its parsed value (new, or the held one after a 304), or why not.
    /// `body` makes it a POST; only a GET is conditional.
    fn fetch(
        &self,
        local401: bool,
        key: &str,
        path: &str,
        body: Option<&str>,
        parse: &dyn Fn(&[u8]) -> Result<Value, String>,
    ) -> Result<(Value, Option<String>), Fail> {
        let held_etag = {
            let inner = self.inner();
            if inner.disabled || self.clock.mono() < inner.held_until {
                return Err(Fail::Skipped);
            }
            inner.cache.get(key).and_then(|c| c.etag.clone())
        };
        let auth = format!("Bearer {}", self.token.expose());
        let url = format!("{API}{path}");
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ];
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        } else if let Some(etag) = &held_etag {
            headers.push(("If-None-Match", etag));
        }
        let payload = body.map(|q| json!({ "query": q }).to_string());
        let request = WebRequest {
            method: if body.is_some() {
                Method::Post
            } else {
                Method::Get
            },
            url: &url,
            headers: &headers,
            body: payload.as_deref().map(str::as_bytes),
            max_bytes: MAX_BYTES,
            timeout: TIMEOUT,
        };
        let reply = self
            .web
            .call(&request)
            .map_err(|e: WebError| Fail::Other(e.to_string()))?;

        // A 403 holds the whole feed only when it is a rate limit: exhausted quota or a
        // `retry-after` (`hold_for`), or a body that says "secondary rate limit". Otherwise it is
        // that one request's permission problem (a private repo), and the next part is asked.
        // (The real web door keeps no body for a non-2xx status, so there the headers decide.)
        let wait = hold_for(&reply, self.clock.now()).or_else(|| {
            (reply.status == 403 && says_secondary_limit(&reply.body)).then_some(DEFAULT_HOLD_S)
        });
        if let Some(wait) = wait {
            let mut inner = self.inner();
            inner.held_until = inner.held_until.max(self.clock.mono() + wait);
        }
        match reply.status {
            // The billing and account-type requests can be refused for this token alone (they need
            // a classic one); that hides the meter, not the tab.
            401 if local401 => Err(Fail::Other("HTTP 401 (this token may not read it)".into())),
            401 => Err(Fail::Rejected),
            304 => self
                .inner()
                .cache
                .get(key)
                .map(|c| (c.value.clone(), c.etag.clone()))
                .ok_or_else(|| Fail::Other("GitHub sent 304 for something never asked".into())),
            200..=299 => {
                // A reply that echoes the token back (an error text, say) must not carry it into
                // the log through what `parse` says about the reply.
                let body = scrub(&reply.body, self.token.expose().as_bytes());
                let value = parse(&body).map_err(Fail::Other)?;
                Ok((value, reply.header("etag").map(str::to_owned)))
            }
            429 => Err(Fail::Limited(wait.unwrap_or(DEFAULT_HOLD_S))),
            403 if wait.is_some() => Err(Fail::Limited(wait.unwrap_or(DEFAULT_HOLD_S))),
            status => Err(Fail::Other(format!("HTTP {status}"))),
        }
    }

    /// `fetch`, remembered; on failure the last good value while it is fresh, else None.
    fn part(
        &self,
        key: &str,
        what: &str,
        path: &str,
        body: Option<&str>,
        parse: &dyn Fn(&[u8]) -> Result<Value, String>,
    ) -> Option<Value> {
        self.part_with(false, key, what, path, body, parse)
    }

    /// `part`; with `local401` a 401 is this request's own problem and does not stop the feed.
    fn part_with(
        &self,
        local401: bool,
        key: &str,
        what: &str,
        path: &str,
        body: Option<&str>,
        parse: &dyn Fn(&[u8]) -> Result<Value, String>,
    ) -> Option<Value> {
        let now = self.clock.mono();
        if let Some(held) = self
            .inner()
            .cache
            .get(key)
            .filter(|c| now - c.at < FRESH_S)
            .map(|c| c.value.clone())
        {
            return Some(held);
        }
        match self.fetch(local401, key, path, body, parse) {
            Ok((value, etag)) => {
                self.inner().cache.insert(
                    key.to_owned(),
                    Cached {
                        value: value.clone(),
                        at: now,
                        etag,
                    },
                );
                return Some(value);
            }
            Err(Fail::Skipped) => {}
            Err(Fail::Rejected) => {
                let mut inner = self.inner();
                if !inner.disabled {
                    inner.disabled = true;
                    tracing::warn!(
                        "GitHub refused the token (HTTP 401); the GitHub tab stays off until the companion restarts"
                    );
                }
            }
            Err(Fail::Limited(wait)) => self.warn.warn_from(
                "GitHub",
                format_args!(
                    "GitHub rate limit reached on {what}; not asking again for {}s",
                    wait as u64
                ),
            ),
            Err(Fail::Other(why)) => self.warn.warn_from(
                "GitHub",
                format_args!("GitHub {what} failed: {}", printable(&why, 200)),
            ),
        }
        self.inner()
            .cache
            .get(key)
            .filter(|c| now - c.at <= STALE_S)
            .map(|c| c.value.clone())
    }

    /// Blocking (network). The `github` payload; a part that fails is left out (once its last
    /// good value is more than an hour old).
    pub fn read(&self) -> Payload {
        let mut payload = Payload::new();
        let contrib = self.part(
            "contrib",
            "contributions",
            "/graphql",
            Some(QUERY),
            &|body| {
                let c = parse_contributions(&reply_of(body)?)?;
                Ok(json!({"user": c.user, "total": c.total, "streak": c.streak, "weeks": c.weeks}))
            },
        );
        if let Some(Value::Object(mut fields)) = contrib {
            if !self.show_contributions {
                fields.retain(|k, _| k == "user");
            }
            payload.extend(fields);
        }
        let mut counts = Map::new();
        for (name, query) in SEARCHES {
            let path = format!("/search/issues?per_page=1&q={}", quote(query));
            let n = self.part(
                &format!("count:{name}"),
                &format!("search ({name})"),
                &path,
                None,
                &|body| total_count(&reply_of(body)?).map(Value::from),
            );
            if let Some(n) = n {
                counts.insert(name.to_owned(), n);
            }
        }
        if !counts.is_empty() {
            payload.insert("counts".into(), counts.into());
        }
        let login = payload
            .get("user")
            .and_then(Value::as_str)
            .filter(|u| repos::valid_login(u))
            .map(str::to_owned);
        let mut ci = Vec::new();
        let mut entries = Vec::new();
        let mut urls = HashMap::new();
        let now = self.clock.now();
        for (index, repo) in self.repos.iter().enumerate() {
            let name = repo.rsplit('/').next().unwrap_or(repo);
            let status = if self.detail {
                let runs = self.runs(repo);
                let status = runs.as_deref().map_or("unknown", repos::legacy_status);
                let facts = login.as_deref().and_then(|me| self.facts(repo, me));
                let id = repos::short_id(index);
                let is_fw =
                    !self.firmware_repo.is_empty() && self.firmware_repo.eq_ignore_ascii_case(repo);
                entries.push(repos::entry(
                    &id,
                    repo,
                    facts.as_ref(),
                    runs.as_deref(),
                    now,
                    is_fw,
                ));
                for pr in facts.iter().flat_map(|f| &f.prs) {
                    urls.insert(format!("{id}:{}", pr.number), (repo.clone(), pr.number));
                }
                status.to_owned()
            } else {
                let path = format!("/repos/{repo}/actions/runs?per_page=1");
                let status = self.part(
                    &format!("ci:{repo}"),
                    &format!("CI status for {repo}"),
                    &path,
                    None,
                    &|body| Ok(Value::from(parse_ci(&reply_of(body)?))),
                );
                status
                    .as_ref()
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned()
            };
            if index < CI_ROWS {
                ci.push(json!({"repo": printable(name, REPO_MAX), "status": status}));
            }
        }
        if !ci.is_empty() {
            payload.insert("ci".into(), ci.into());
        }
        if !entries.is_empty() {
            payload.insert("repos".into(), entries.into());
            self.inner().pr_urls = urls;
        }
        if self.detail
            && self.minutes_meter
            && let Some(minutes) = self.minutes()
        {
            payload.insert("minutes".into(), json!({"github": minutes}));
        }
        payload
    }

    /// The latest workflow runs of `repo`, or None when they could not be read.
    fn runs(&self, repo: &str) -> Option<Vec<repos::Run>> {
        let path = format!(
            "/repos/{repo}/actions/runs?per_page={}",
            repos::RUNS_LOOKED_AT
        );
        let value = self.part(
            &format!("runs:{repo}"),
            &format!("CI runs for {repo}"),
            &path,
            None,
            &|body| serde_json::to_value(repos::parse_runs(body)?).map_err(|e| e.to_string()),
        )?;
        serde_json::from_value(value).ok()
    }

    /// What the one GraphQL query says about `repo`, or None when it could not be read.
    fn facts(&self, repo: &str, me: &str) -> Option<repos::RepoFacts> {
        let query = repos::repo_query(repo, me);
        let value = self.part(
            &format!("repo:{repo}"),
            &format!("the repository {repo}"),
            "/graphql",
            Some(&query),
            &|body| serde_json::to_value(repos::parse_repo(body, me)?).map_err(|e| e.to_string()),
        )?;
        serde_json::from_value(value).ok()
    }

    /// The `minutes.github` object: the month's Actions minutes used (and the allowance when the
    /// person set it). Asked about once an hour, whatever the answer; None when never read.
    fn minutes(&self) -> Option<Value> {
        let now = self.clock.mono();
        let held = self.inner().minutes;
        let used = match held {
            Some((at, used)) if now - at < MINUTES_PERIOD_S => used,
            _ => {
                let fresh = self.read_minutes();
                // A failed read keeps the last good number for an hour.
                let used = fresh.or(held.and_then(|(at, u)| (now - at <= STALE_S).then_some(u)?));
                self.inner().minutes = Some((now, used));
                used
            }
        }?;
        Some(match self.included {
            Some(included) => json!({"used": used, "included": included}),
            None => json!({"used": used}),
        })
    }

    fn read_minutes(&self) -> Option<u64> {
        let owner = if self.minutes_owner.is_empty() {
            self.repos.first()?.split('/').next()?.to_owned()
        } else {
            self.minutes_owner.clone()
        };
        if !valid_repo(&format!("{owner}/x")) {
            return None;
        }
        // A user or an organization decides which usage endpoint it has.
        let kind = self.part_with(
            true,
            &format!("owner:{owner}"),
            "the account type",
            &format!("/users/{owner}"),
            None,
            &|body| {
                let v: Value = serde_json::from_slice(body)
                    .map_err(|_| "GitHub sent a reply that isn't JSON".to_string())?;
                Ok(v.get("type").cloned().unwrap_or(Value::Null))
            },
        )?;
        let (year, month) = repos::year_month(self.clock.now());
        let path = if kind.as_str() == Some("Organization") {
            format!("/organizations/{owner}/settings/billing/usage?year={year}&month={month}")
        } else {
            format!("/users/{owner}/settings/billing/usage?year={year}&month={month}")
        };
        self.part_with(
            true,
            &format!("usage:{owner}"),
            "Actions minutes",
            &path,
            None,
            &|body| repos::parse_usage(body).map(Value::from),
        )?
        .as_u64()
    }

    /// The URL of a pull request the last message listed, by the id the board names it with.
    /// Built from the configured repository and the number, never taken from GitHub.
    pub fn pr_url(&self, id: &str) -> Option<String> {
        let (repo, number) = self.inner().pr_urls.get(id).cloned()?;
        pr_link(&repo, number)
    }
}

/// Sends the reading every five minutes, changed or not (the board shows how old it is). The
/// source outlives this feed and a session (cache, ETags, limits).
pub struct GithubFeed {
    source: Arc<Github>,
}

impl GithubFeed {
    pub fn new(source: Arc<Github>) -> Self {
        Self { source }
    }
}

/// feeds.py GITHUB_PERIOD_S.
pub const PERIOD: Duration = Duration::from_secs(300);
/// feeds.py PROVIDER_TIMEOUT_S: a read has its own 20 s limit per request, this is for the feed.
const FEED_TIMEOUT: Duration = Duration::from_secs(90);

impl Feed for GithubFeed {
    fn name(&self) -> &'static str {
        "github"
    }

    fn policy(&self) -> Policy {
        Policy {
            timeout: FEED_TIMEOUT,
            always: true,
            backoff: true,
            ..Policy::new(PERIOD)
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        if self.source.available() {
            vec!["github"]
        } else {
            vec![]
        }
    }

    fn read(&mut self) -> Result<Option<Payload>, String> {
        Ok(Some(self.source.read()))
    }
}

#[cfg(test)]
mod repos_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wiremock_tests;
