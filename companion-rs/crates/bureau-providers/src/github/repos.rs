//! The repository part of the `github` message (PROTOCOL.md "`repos` and `minutes`"): what the
//! per-repository GraphQL query and the workflow-runs list say, kept with epoch times, and the
//! entry the board gets, built with ages as of the moment of sending.
//!
//! Pure: no I/O. A reply that does not say what is needed is an error, never a zero: a
//! repository that could not be read goes out with its id and name only.

use std::str::FromStr;

use bureau_core::board_slots::{self, fit_printable};
use bureau_core::text::printable;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Pull requests listed for a repository.
pub const MAX_PRS: usize = 3;
/// Open pull requests looked at to find those that need the user (newest first).
const LOOK_AT_PRS: usize = 30;
/// Workflow runs looked at to find the default branch's and another branch's latest.
pub const RUNS_LOOKED_AT: usize = 10;
/// The triage labels, in the order of `RepoFacts::labels`.
pub const TRIAGE_LABELS: [&str; 4] = [
    "needs-triage",
    "ready-for-agent",
    "ready-for-human",
    "needs-info",
];

/// The board's short name for the repository at `index` of the list.
pub fn short_id(index: usize) -> String {
    format!("r{index}")
}

/// A GitHub login is letters, digits and hyphens: nothing else goes into a query.
pub fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The one GraphQL query that reads everything about `repo` ("owner/name", already checked by
/// `valid_repo`) for `login` (checked by `valid_login`): both end up inside string literals, so
/// neither can hold a quote.
pub fn repo_query(repo: &str, login: &str) -> String {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let labels: String = TRIAGE_LABELS
        .iter()
        .enumerate()
        .map(|(i, l)| {
            format!("l{i}: label(name: \"{l}\") {{ issues(states: OPEN) {{ totalCount }} }}\n")
        })
        .collect();
    format!(
        "query {{
  repository(owner: \"{owner}\", name: \"{name}\") {{
    defaultBranchRef {{ name target {{ ... on Commit {{ committedDate }} }} }}
    latestRelease {{ tagName }}
    open: issues(states: OPEN) {{ totalCount }}
    assigned: issues(states: OPEN, filterBy: {{assignee: \"{login}\"}}) {{ totalCount }}
    {labels}
    pullRequests(states: OPEN, first: {LOOK_AT_PRS}, orderBy: {{field: CREATED_AT, direction: DESC}}) {{
      nodes {{
        number title isDraft createdAt reviewDecision
        author {{ login }}
        reviewRequests(first: 20) {{ nodes {{ requestedReviewer {{ ... on User {{ login }} }} }} }}
        commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ state }} }} }} }}
      }}
    }}
  }}
  mine: search(query: \"repo:{owner}/{name} is:open is:pr author:{login}\", type: ISSUE) {{ issueCount }}
  reviews: search(query: \"repo:{owner}/{name} is:open is:pr review-requested:{login}\", type: ISSUE) {{ issueCount }}
  other: search(query: \"repo:{owner}/{name} is:open is:issue assignee:{login} -label:ready-for-human\", type: ISSUE) {{ issueCount }}
}}
"
    )
}

/// One pull request that needs the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrFacts {
    pub number: u64,
    pub title: String,
    pub draft: bool,
    /// Epoch seconds.
    pub created: Option<f64>,
    pub ci: String,
    pub review: String,
}

/// What the repository query said. `None` is "the reply did not say", never 0, except
/// `labels`, where `None` means the repository has no such label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoFacts {
    pub default_branch: Option<String>,
    /// Epoch seconds of the last commit on the default branch.
    pub head_at: Option<f64>,
    pub release: Option<String>,
    pub open: Option<u64>,
    pub assigned: Option<u64>,
    pub labels: [Option<u64>; 4],
    pub mine: Option<u64>,
    pub reviews: Option<u64>,
    pub other_assigned: Option<u64>,
    pub prs: Vec<PrFacts>,
}

fn epoch(text: Option<&Value>) -> Option<f64> {
    let t = jiff::Timestamp::from_str(text?.as_str()?).ok()?;
    Some(t.as_second() as f64)
}

/// No count goes past what the board shows (PROTOCOL.md): a huge or hostile number is capped.
const COUNT_MAX: u64 = 1_000_000_000;

fn cap(n: u64) -> u64 {
    n.min(COUNT_MAX)
}

fn total(v: Option<&Value>) -> Option<u64> {
    v?.as_u64()
}

fn text(v: Option<&Value>) -> Option<&str> {
    v?.as_str()
}

/// A rollup state as the board's CI word.
fn rollup(state: Option<&str>) -> &'static str {
    match state {
        Some("SUCCESS") => "success",
        Some("FAILURE" | "ERROR") => "failure",
        Some("PENDING" | "EXPECTED") => "running",
        _ => "unknown",
    }
}

/// The GraphQL reply for one repository. An error when the repository is missing (no access,
/// renamed) or a count it needs is not a number.
pub fn parse_repo(body: &[u8], login: &str) -> Result<RepoFacts, String> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| "GitHub sent a reply that isn't JSON".to_string())?;
    let data = v.get("data");
    let Some(repo) = data
        .and_then(|d| d.get("repository"))
        .filter(|r| r.is_object())
    else {
        let why = v
            .get("errors")
            .and_then(|e| e.get(0))
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(|m| printable(m, 80));
        return Err(match why {
            Some(m) => format!("GitHub can't read the repository ({m})"),
            None => "GitHub can't read the repository".into(),
        });
    };
    let need = |what: &str, n: Option<u64>| n.ok_or_else(|| format!("GitHub sent no {what}"));
    let mut labels = [None; 4];
    for (i, slot) in labels.iter_mut().enumerate() {
        let label = repo.get(format!("l{i}")).filter(|l| l.is_object());
        if let Some(label) = label {
            let n = total(label.get("issues").and_then(|x| x.get("totalCount")));
            *slot = Some(need("label count", n)?);
        }
    }
    let nodes = repo
        .get("pullRequests")
        .and_then(|p| p.get("nodes"))
        .and_then(Value::as_array);
    let mut prs = Vec::new();
    for node in nodes.into_iter().flatten().filter(|n| n.is_object()) {
        let Some(number) = node.get("number").and_then(Value::as_u64) else {
            continue;
        };
        let author = text(node.get("author").and_then(|a| a.get("login")));
        let asked_me = node
            .get("reviewRequests")
            .and_then(|r| r.get("nodes"))
            .and_then(Value::as_array)
            .is_some_and(|list| {
                list.iter().any(|r| {
                    text(r.get("requestedReviewer").and_then(|x| x.get("login")))
                        .is_some_and(|l| l.eq_ignore_ascii_case(login))
                })
            });
        let mine = author.is_some_and(|a| a.eq_ignore_ascii_case(login));
        if !(mine || asked_me) {
            continue;
        }
        let draft = node.get("isDraft").and_then(Value::as_bool) == Some(true);
        let review = if draft {
            "draft"
        } else {
            match text(node.get("reviewDecision")) {
                Some("APPROVED") => "approved",
                Some("CHANGES_REQUESTED") => "changes",
                Some("REVIEW_REQUIRED") => "review",
                _ => "none",
            }
        };
        let state = text(
            node.get("commits")
                .and_then(|c| c.get("nodes"))
                .and_then(|n| n.get(0))
                .and_then(|n| n.get("commit"))
                .and_then(|c| c.get("statusCheckRollup"))
                .and_then(|s| s.get("state")),
        );
        prs.push(PrFacts {
            number,
            title: fit_printable(
                text(node.get("title")).unwrap_or(""),
                board_slots::GITHUB_PR_TITLE,
            ),
            draft,
            created: epoch(node.get("createdAt")),
            ci: rollup(state).into(),
            review: review.into(),
        });
        if prs.len() == MAX_PRS {
            break;
        }
    }
    let branch = repo.get("defaultBranchRef").filter(|b| b.is_object());
    Ok(RepoFacts {
        default_branch: text(branch.and_then(|b| b.get("name"))).map(|n| printable(n, 60)),
        head_at: epoch(
            branch
                .and_then(|b| b.get("target"))
                .and_then(|t| t.get("committedDate")),
        ),
        release: text(repo.get("latestRelease").and_then(|r| r.get("tagName")))
            .map(|t| fit_printable(t, board_slots::GITHUB_TAG)),
        open: total(repo.get("open").and_then(|o| o.get("totalCount"))),
        assigned: total(repo.get("assigned").and_then(|o| o.get("totalCount"))),
        labels,
        mine: total(
            v.get("data")
                .and_then(|d| d.get("mine"))
                .and_then(|s| s.get("issueCount")),
        ),
        reviews: total(
            v.get("data")
                .and_then(|d| d.get("reviews"))
                .and_then(|s| s.get("issueCount")),
        ),
        other_assigned: total(
            v.get("data")
                .and_then(|d| d.get("other"))
                .and_then(|s| s.get("issueCount")),
        ),
        prs,
    })
}

/// One workflow run, as much as the board uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub branch: String,
    /// success | failure | running | unknown (as `parse_ci` words it).
    pub state: String,
    /// Epoch seconds the run started (or was created).
    pub at: Option<f64>,
}

/// The workflow-runs reply: the latest runs, newest first. An empty list is fine (no CI); a body
/// with no list at all is an error.
pub fn parse_runs(body: &[u8]) -> Result<Vec<Run>, String> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| "GitHub sent a reply that isn't JSON".to_string())?;
    let list = v
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or("GitHub sent no workflow runs")?;
    Ok(list
        .iter()
        .take(RUNS_LOOKED_AT)
        .map(|r| {
            let status = text(r.get("status"));
            let state = if status != Some("completed") {
                "running"
            } else {
                match text(r.get("conclusion")) {
                    Some("success") => "success",
                    Some("failure" | "timed_out" | "startup_failure") => "failure",
                    _ => "unknown",
                }
            };
            Run {
                branch: printable(text(r.get("head_branch")).unwrap_or(""), 80),
                state: state.into(),
                at: epoch(r.get("run_started_at")).or_else(|| epoch(r.get("created_at"))),
            }
        })
        .collect())
}

fn age(now: f64, at: Option<f64>) -> Option<u64> {
    at.map(|t| (now - t).clamp(0.0, 1e9) as u64)
}

/// The entry for one repository. `facts` / `runs` are None when that part could not be read; with
/// neither the entry is just `id` and `name`. `is_firmware`: the board's firmware is released here.
pub fn entry(
    id: &str,
    repo: &str,
    facts: Option<&RepoFacts>,
    runs: Option<&[Run]>,
    now: f64,
    is_firmware: bool,
) -> Value {
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let mut e = Map::new();
    e.insert("id".into(), id.into());
    e.insert(
        "name".into(),
        fit_printable(name, board_slots::GITHUB_REPO).into(),
    );
    if let Some(runs) = runs {
        let default = facts
            .and_then(|f| f.default_branch.as_deref())
            .unwrap_or("main");
        let main = runs.iter().find(|r| r.branch == default);
        let other = runs.iter().find(|r| r.branch != default);
        let mut ci = Map::new();
        ci.insert(
            "main".into(),
            main.map_or("unknown", |r| r.state.as_str()).into(),
        );
        if let Some(o) = other {
            ci.insert("branch".into(), o.state.clone().into());
            ci.insert(
                "branch_name".into(),
                fit_printable(&o.branch, board_slots::GITHUB_BRANCH).into(),
            );
        }
        let newest = [main, other]
            .into_iter()
            .flatten()
            .filter_map(|r| r.at)
            .fold(None, |best: Option<f64>, t| {
                Some(best.map_or(t, |b| b.max(t)))
            });
        if let Some(a) = age(now, newest) {
            ci.insert("age_s".into(), a.into());
        }
        e.insert("ci".into(), ci.into());
    }
    if let Some(f) = facts {
        if let (Some(mine), Some(reviews)) = (f.mine, f.reviews) {
            e.insert(
                "prs_need_you".into(),
                cap(mine.saturating_add(reviews)).into(),
            );
        }
        if let Some(other) = f.other_assigned {
            let ready = f.labels.get(2).copied().flatten().unwrap_or(0);
            e.insert(
                "issues_for_you".into(),
                cap(ready.saturating_add(other)).into(),
            );
        }
        // A pull request's id is named back in `pr:<id>`: the board drops one longer than its
        // slot, so such a pull request (a number of more than a dozen digits) is not sent.
        let prs: Vec<Value> = f
            .prs
            .iter()
            .map(|p| (p, format!("{id}:{}", p.number)))
            .filter(|(_, pr_id)| pr_id.len() <= board_slots::GITHUB_PR_ID)
            .map(|(p, pr_id)| {
                let mut o = json!({
                    "id": pr_id,
                    "number": p.number,
                    "title": p.title,
                    "ci": p.ci,
                    "review": p.review,
                });
                if let (Some(a), Some(map)) = (age(now, p.created), o.as_object_mut()) {
                    map.insert("age_s".into(), a.into());
                }
                o
            })
            .collect();
        e.insert("prs".into(), prs.into());
        let mut labels = Map::new();
        if let Some(n) = f.open {
            labels.insert("open".into(), cap(n).into());
        }
        if let Some(n) = f.assigned {
            labels.insert("assigned".into(), cap(n).into());
        }
        labels.insert("triage".into(), f.labels.iter().any(Option::is_some).into());
        for (key, count) in [
            "needs_triage",
            "ready_for_agent",
            "ready_for_human",
            "needs_info",
        ]
        .into_iter()
        .zip(f.labels)
        {
            labels.insert(key.into(), cap(count.unwrap_or(0)).into());
        }
        e.insert("labels".into(), labels.into());
        if let Some(tag) = &f.release {
            e.insert("release".into(), tag.clone().into());
        }
        if let Some(a) = age(now, f.head_at) {
            e.insert("last_commit_age_s".into(), a.into());
        }
        if is_firmware && let Some(tag) = &f.release {
            let latest = tag.strip_prefix('v').unwrap_or(tag);
            e.insert(
                "firmware".into(),
                json!({"latest": fit_printable(latest, board_slots::GITHUB_TAG)}),
            );
        }
    }
    e.into()
}

/// The board's `ci` status for the legacy list: the newest run of any branch.
pub fn legacy_status(runs: &[Run]) -> &str {
    runs.first().map_or("unknown", |r| r.state.as_str())
}

/// Seconds of a month's start and the `year`/`month` of `now` (UTC), for the usage query.
pub fn year_month(now: f64) -> (i16, i8) {
    let t = jiff::Timestamp::from_second(now as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let d = jiff::tz::TimeZone::UTC.to_datetime(t).date();
    (d.year(), d.month())
}

/// The month's GitHub Actions minutes from a usage report (PROTOCOL.md / the spec's "Verified"
/// notes): the sum of `quantity` over items whose `product` is `actions` and `unitType` is
/// `Minutes`. An error when the reply has no `usageItems` list; an empty list is 0 minutes used.
pub fn parse_usage(body: &[u8]) -> Result<u64, String> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| "GitHub sent a reply that isn't JSON".to_string())?;
    let items = v
        .get("usageItems")
        .and_then(Value::as_array)
        .ok_or("GitHub sent no usage items")?;
    let sum: f64 = items
        .iter()
        .filter(|i| {
            text(i.get("product")).is_some_and(|p| p.eq_ignore_ascii_case("actions"))
                && text(i.get("unitType")).is_some_and(|u| u.eq_ignore_ascii_case("minutes"))
        })
        .filter_map(|i| i.get("quantity").and_then(Value::as_f64))
        .filter(|q| q.is_finite() && *q >= 0.0)
        .sum();
    Ok(sum.round().min(1e9) as u64)
}
