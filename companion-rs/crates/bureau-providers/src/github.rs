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
//!   a `403` that says when to retry) nothing more is asked until the limit resets, and the
//!   last good values keep showing;
//! - a part read less than a minute ago is not asked again (`FRESH_S`): a board that reconnects
//!   in a burst gets the held values, not a round of requests each time;
//! - a `401` means the token is refused: the feed stops asking until the companion restarts,
//!   with one log line, never a retry every round.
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
use serde_json::{Map, Value, json};

use crate::web::{Clock, Method, WebError, WebGet, WebReply, WebRequest};

pub const API: &str = "https://api.github.com";
/// Columns in the board's chart.
pub const WEEKS: usize = 20;
/// CI rows on the board.
pub const MAX_REPOS: usize = 4;
/// A part that fails keeps its last good value this long.
pub const STALE_S: f64 = 60.0 * 60.0;
const MAX_BYTES: usize = 4 << 20;
/// One request's limit (net.py's default is 20 s).
const TIMEOUT: Duration = Duration::from_secs(20);
/// The longest a rate limit holds the feed back, whatever the headers say.
const MAX_HOLD_S: f64 = 60.0 * 60.0;
/// How long a limit with no date holds the feed back (GitHub asks for at least a minute). A
/// `403` that carries no rate-limit header is held the same way: it is most likely GitHub's
/// secondary limit, which sends none.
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
    /// "owner/name", for CI status.
    pub repos: Vec<String>,
}

impl Default for GithubConfig {
    fn default() -> Self {
        Self {
            token: Token::new(""),
            repos: Vec::new(),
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
        Self { token, repos }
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

/// Python's `int(x)` of a JSON number (0 for anything else).
fn int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        _ => 0,
    }
}

/// GraphQL reply -> contributions. An error when the reply has no calendar (a 200 with an
/// `errors` body: rate limit, SAML): unknown must not turn into zeros.
pub fn parse_contributions(data: &Value) -> Result<Contributions, String> {
    let viewer = data.pointer("/data/viewer").filter(|v| v.is_object());
    let Some(viewer) = viewer else {
        let first = data
            .get("errors")
            .and_then(Value::as_array)
            .and_then(|e| e.first())
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(|m| printable(&m.chars().take(80).collect::<String>(), 320));
        return Err(match first {
            Some(m) => format!("GitHub sent no contributions ({m})"),
            None => "GitHub sent no contributions".into(),
        });
    };
    let cal = viewer
        .pointer("/contributionsCollection/contributionCalendar")
        .filter(|c| c.is_object() && c.get("totalContributions").is_some())
        .ok_or("GitHub sent no contribution calendar")?;
    let weeks_json: &[Value] = cal
        .get("weeks")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let days_of = |w: &Value| -> Vec<Value> {
        w.get("contributionDays")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let days: Vec<Value> = weeks_json.iter().flat_map(days_of).collect();

    // Streak: days in a row with a contribution, ending today (or yesterday, so the streak
    // doesn't read 0 every morning before the first commit).
    let mut counts: Vec<i64> = days
        .iter()
        .map(|d| int(d.get("contributionCount")))
        .collect();
    if counts.last() == Some(&0) {
        counts.pop();
    }
    let streak = counts.iter().rev().take_while(|c| **c != 0).count() as u32;

    let start = weeks_json.len().saturating_sub(WEEKS);
    let weeks = weeks_json[start..]
        .iter()
        .map(|w| {
            days_of(w)
                .iter()
                .map(|d| level(d.get("contributionLevel").and_then(Value::as_str)))
                .collect()
        })
        .collect();
    Ok(Contributions {
        user: printable(
            &viewer
                .get("login")
                .map(|l| l.as_str().map_or_else(|| l.to_string(), str::to_owned))
                .unwrap_or_default(),
            USER_MAX,
        ),
        total: int(cal.get("totalContributions")),
        streak,
        weeks,
    })
}

/// A search reply's `total_count`; an error when it has none (never 0 for unknown).
pub fn total_count(data: &Value) -> Result<u64, String> {
    data.get("total_count")
        .and_then(Value::as_u64)
        .ok_or_else(|| "GitHub search sent no total_count".into())
}

/// Latest workflow run of a repo -> success | failure | running | unknown.
pub fn parse_ci(data: &Value) -> &'static str {
    let Some(run) = data
        .get("workflow_runs")
        .and_then(Value::as_array)
        .and_then(|r| r.first())
    else {
        return "unknown";
    };
    if run.get("status").and_then(Value::as_str) != Some("completed") {
        return "running"; // queued, in_progress, waiting...
    }
    match run.get("conclusion").and_then(Value::as_str) {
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

// ---- the source --------------------------------------------------------------------------------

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
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    warn: WarnBudget,
}

impl Github {
    /// A repository that isn't "owner/name" is left out with a warning; at most four are kept.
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
        key: &str,
        path: &str,
        body: Option<&str>,
        parse: &dyn Fn(&Value) -> Result<Value, String>,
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

        let wait =
            hold_for(&reply, self.clock.now()).or((reply.status == 403).then_some(DEFAULT_HOLD_S));
        if let Some(wait) = wait {
            let mut inner = self.inner();
            inner.held_until = inner.held_until.max(self.clock.mono() + wait);
        }
        match reply.status {
            401 => Err(Fail::Rejected),
            304 => self
                .inner()
                .cache
                .get(key)
                .map(|c| (c.value.clone(), c.etag.clone()))
                .ok_or_else(|| Fail::Other("GitHub sent 304 for something never asked".into())),
            200..=299 => {
                let data: Value = serde_json::from_slice(&reply.body)
                    .map_err(|_| Fail::Other("GitHub sent a reply that isn't JSON".into()))?;
                let value = parse(&data).map_err(Fail::Other)?;
                Ok((value, reply.header("etag").map(str::to_owned)))
            }
            429 => Err(Fail::Limited(wait.unwrap_or(DEFAULT_HOLD_S))),
            403 => Err(Fail::Limited(wait.unwrap_or(DEFAULT_HOLD_S))),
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
        parse: &dyn Fn(&Value) -> Result<Value, String>,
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
        match self.fetch(key, path, body, parse) {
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
        let contrib = self.part("contrib", "contributions", "/graphql", Some(QUERY), &|d| {
            let c = parse_contributions(d)?;
            Ok(json!({"user": c.user, "total": c.total, "streak": c.streak, "weeks": c.weeks}))
        });
        if let Some(Value::Object(fields)) = contrib {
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
                &|d| total_count(d).map(Value::from),
            );
            if let Some(n) = n {
                counts.insert(name.to_owned(), n);
            }
        }
        if !counts.is_empty() {
            payload.insert("counts".into(), counts.into());
        }
        let mut ci = Vec::new();
        for repo in &self.repos {
            let path = format!("/repos/{repo}/actions/runs?per_page=1");
            let status = self.part(
                &format!("ci:{repo}"),
                &format!("CI status for {repo}"),
                &path,
                None,
                &|d| Ok(Value::from(parse_ci(d))),
            );
            let name = repo.rsplit('/').next().unwrap_or(repo);
            ci.push(json!({
                "repo": printable(name, REPO_MAX),
                "status": status.as_ref().and_then(Value::as_str).unwrap_or("unknown"),
            }));
        }
        if !ci.is_empty() {
            payload.insert("ci".into(), ci.into());
        }
        payload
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
mod tests;
