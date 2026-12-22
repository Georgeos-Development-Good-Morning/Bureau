//! The overview and repository parts of the `github` message: parsing the repository query and the
//! runs, the entry the board gets, the Actions minutes, the pull-request table, and the message's
//! JSON (snapshots), with recorded-shape replies and a fake web door. Never the real API.

use super::repos::{self, RepoFacts};
use super::*;
use crate::web::fakes::FakeClock;
use std::sync::Mutex;

pub(super) const TOKEN: &str = "ghp_SECRETSECRETSECRET";
/// 2026-12-04T12:00:00Z
pub(super) const NOW: f64 = 1_796_385_600.0;

fn iso(secs_ago: i64) -> String {
    jiff::Timestamp::from_second(NOW as i64 - secs_ago)
        .unwrap()
        .to_string()
}

/// What the repository query answers for "me/app" (a recorded shape; the user is `octo`).
pub(super) fn repo_reply() -> Value {
    json!({"data": {
        "repository": {
            "defaultBranchRef": {"name": "main", "target": {"committedDate": iso(5400)}},
            "latestRelease": {"tagName": "v0.4.12"},
            "open": {"totalCount": 12},
            "assigned": {"totalCount": 4},
            "l0": {"issues": {"totalCount": 2}},
            "l1": {"issues": {"totalCount": 3}},
            "l2": {"issues": {"totalCount": 1}},
            "l3": null,
            "pullRequests": {"nodes": [
                {"number": 41, "title": "Add the repository page", "isDraft": false,
                 "createdAt": iso(7200), "reviewDecision": "APPROVED",
                 "author": {"login": "octo"}, "reviewRequests": {"nodes": []},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]},
                 "url": "https://evil.example/steal"},
                {"number": 40, "title": "Someone else's, not asking me", "isDraft": false,
                 "createdAt": iso(8000), "reviewDecision": null,
                 "author": {"login": "other"}, "reviewRequests": {"nodes": [
                     {"requestedReviewer": {"login": "third"}}, {"requestedReviewer": {}}]},
                 "commits": {"nodes": []}},
                {"number": 39, "title": "Ask for my review", "isDraft": false,
                 "createdAt": iso(93600), "reviewDecision": "REVIEW_REQUIRED",
                 "author": {"login": "other"}, "reviewRequests": {"nodes": [
                     {"requestedReviewer": {"login": "OCTO"}}]},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "PENDING"}}}]}},
                {"number": 37, "title": "Draft: minutes meter", "isDraft": true,
                 "createdAt": iso(259200), "reviewDecision": "CHANGES_REQUESTED",
                 "author": {"login": "octo"}, "reviewRequests": {"nodes": []},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}},
                {"number": 36, "title": "A fourth of mine: not listed", "isDraft": false,
                 "createdAt": iso(300000), "reviewDecision": null,
                 "author": {"login": "octo"}, "reviewRequests": {"nodes": []},
                 "commits": {"nodes": []}},
            ]},
        },
        "mine": {"issueCount": 2}, "reviews": {"issueCount": 1}, "other": {"issueCount": 2},
    }})
}

fn run(status: &str, conclusion: Value, branch: &str, started: i64) -> Value {
    json!({"status": status, "conclusion": conclusion, "head_branch": branch,
           "run_started_at": iso(started), "created_at": iso(started + 10)})
}

pub(super) fn runs_reply() -> Value {
    json!({"workflow_runs": [
        run("in_progress", Value::Null, "feat/github-tab", 240),
        run("completed", json!("success"), "main", 3600),
        run("completed", json!("failure"), "old-branch", 90000),
    ]})
}

pub(super) fn usage_reply() -> Value {
    json!({"usageItems": [
        {"date": "2026-12-01", "product": "actions", "sku": "actions_linux", "quantity": 1000.0,
         "unitType": "Minutes", "netAmount": 0.0},
        {"date": "2026-12-02", "product": "Actions", "sku": "actions_windows", "quantity": 240.4,
         "unitType": "Minutes"},
        {"date": "2026-12-02", "product": "copilot", "sku": "x", "quantity": 99.0, "unitType": "Requests"},
        {"date": "2026-12-02", "product": "actions", "sku": "storage", "quantity": 5.0, "unitType": "GigabyteHours"},
    ]})
}

// ---- parsing ---------------------------------------------------------------------------------

#[test]
fn the_repository_reply_is_read_into_what_the_board_needs() {
    let f = repos::parse_repo(repo_reply().to_string().as_bytes(), "octo").unwrap();
    assert_eq!(f.default_branch.as_deref(), Some("main"));
    assert_eq!(f.release.as_deref(), Some("v0.4.12"));
    assert_eq!((f.open, f.assigned), (Some(12), Some(4)));
    assert_eq!(f.labels, [Some(2), Some(3), Some(1), None]);
    assert_eq!(
        (f.mine, f.reviews, f.other_assigned),
        (Some(2), Some(1), Some(2))
    );
    // Only mine and the ones that ask me, newest first, three at most.
    let numbers: Vec<_> = f.prs.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [41, 39, 37]);
    let by = |n: u64| f.prs.iter().find(|p| p.number == n).unwrap();
    assert_eq!(
        (by(41).ci.as_str(), by(41).review.as_str()),
        ("success", "approved")
    );
    assert_eq!(
        (by(39).ci.as_str(), by(39).review.as_str()),
        ("running", "review")
    );
    assert_eq!(
        (by(37).ci.as_str(), by(37).review.as_str()),
        ("failure", "draft")
    );
    assert_eq!(f.head_at, Some(NOW - 5400.0));
}

#[test]
fn a_repository_that_is_missing_or_a_count_that_is_not_a_number_is_an_error_not_zeros() {
    for bad in [
        json!({"data": {"repository": null}, "errors": [{"message": "Could not resolve\u{1b}[31m"}]}),
        json!({"data": null}),
        json!({}),
        json!([]),
    ] {
        let e = repos::parse_repo(bad.to_string().as_bytes(), "octo").unwrap_err();
        assert!(e.contains("can't read"), "{e}");
        assert!(!e.contains('\u{1b}'));
    }
    let mut v = repo_reply();
    v["data"]["repository"]["l0"] = json!({"issues": {"totalCount": "many"}});
    assert!(repos::parse_repo(v.to_string().as_bytes(), "octo").is_err());
    assert!(repos::parse_repo(b"<html>", "octo").is_err());
    // A count the reply left out is unknown, not 0.
    let mut v = repo_reply();
    v["data"]["mine"] = Value::Null;
    let f = repos::parse_repo(v.to_string().as_bytes(), "octo").unwrap();
    assert_eq!(f.mine, None);
}

#[test]
fn a_title_is_cut_in_bytes_at_a_character_boundary_and_stripped_of_control_characters() {
    let mut v = repo_reply();
    let long = format!("{}\u{1b}[31m", "é".repeat(40));
    v["data"]["repository"]["pullRequests"]["nodes"][0]["title"] = long.into();
    let f = repos::parse_repo(v.to_string().as_bytes(), "octo").unwrap();
    let title = &f.prs[0].title;
    assert!(
        title.len() <= board_slots::GITHUB_PR_TITLE && !title.contains('\u{1b}'),
        "{title}"
    );
    assert!(title.chars().all(|c| c == 'é'));
}

#[test]
fn the_query_names_the_repository_and_the_user_and_nothing_else() {
    let q = repos::repo_query("me/app", "octo");
    assert!(q.contains("repository(owner: \"me\", name: \"app\")"));
    assert!(q.contains("assignee: \"octo\""));
    assert!(q.contains("repo:me/app is:open is:pr author:octo"));
    assert!(q.contains("label(name: \"ready-for-human\")"));
    assert!(repos::valid_login("octo-cat9"));
    for bad in ["", "a\"b", "a b", "a\nb", "é", &"x".repeat(40)] {
        assert!(!repos::valid_login(bad), "{bad:?}");
    }
}

#[test]
fn the_runs_say_main_and_the_latest_other_branch() {
    let runs = repos::parse_runs(runs_reply().to_string().as_bytes()).unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(
        repos::legacy_status(&runs),
        "running",
        "the newest run of any branch"
    );
    assert!(
        repos::parse_runs(br#"{"workflow_runs": []}"#)
            .unwrap()
            .is_empty()
    );
    assert!(repos::parse_runs(br#"{"total_count": 0}"#).is_err());
    assert!(repos::parse_runs(b"nope").is_err());
}

#[test]
fn usage_adds_up_actions_minutes_only() {
    assert_eq!(
        repos::parse_usage(usage_reply().to_string().as_bytes()),
        Ok(1240)
    );
    assert_eq!(repos::parse_usage(br#"{"usageItems": []}"#), Ok(0));
    assert!(repos::parse_usage(br#"{"message": "Not Found"}"#).is_err());
    assert!(repos::parse_usage(b"x").is_err());
    assert_eq!(repos::year_month(NOW), (2026, 12));
}

// ---- the entry the board gets ------------------------------------------------------------------

fn facts() -> RepoFacts {
    repos::parse_repo(repo_reply().to_string().as_bytes(), "octo").unwrap()
}

fn runs() -> Vec<repos::Run> {
    repos::parse_runs(runs_reply().to_string().as_bytes()).unwrap()
}

#[test]
fn the_entry_has_the_documented_shape() {
    let e = repos::entry("r0", "me/app", Some(&facts()), Some(&runs()), NOW, true);
    assert_eq!(
        e,
        json!({
            "id": "r0", "name": "app",
            "ci": {"main": "success", "branch": "running", "branch_name": "feat/github-tab", "age_s": 240},
            "prs_need_you": 3, "issues_for_you": 3,
            "prs": [
                {"id": "r0:41", "number": 41, "title": "Add the repository page", "ci": "success",
                 "review": "approved", "age_s": 7200},
                {"id": "r0:39", "number": 39, "title": "Ask for my review", "ci": "running",
                 "review": "review", "age_s": 93600},
                {"id": "r0:37", "number": 37, "title": "Draft: minutes meter", "ci": "failure",
                 "review": "draft", "age_s": 259200},
            ],
            "labels": {"open": 12, "assigned": 4, "triage": true, "needs_triage": 2,
                       "ready_for_agent": 3, "ready_for_human": 1, "needs_info": 0},
            "release": "v0.4.12", "last_commit_age_s": 5400,
            "firmware": {"latest": "0.4.12"},
        })
    );
    // Another repository: no firmware.
    let e = repos::entry("r1", "me/site", Some(&facts()), Some(&runs()), NOW, false);
    assert!(e.get("firmware").is_none());
}

#[test]
fn what_could_not_be_read_is_left_out_never_zero() {
    let only = repos::entry("r2", "me/private", None, None, NOW, false);
    assert_eq!(only, json!({"id": "r2", "name": "private"}));
    // Runs but no repository facts: CI is there, the counts are not.
    let ci = repos::entry("r2", "me/private", None, Some(&runs()), NOW, false);
    assert!(
        ci.get("ci").is_some() && ci.get("prs_need_you").is_none() && ci.get("labels").is_none()
    );
    // Facts but no runs, and one count missing: only that count is left out.
    let mut f = facts();
    f.mine = None;
    let e = repos::entry("r2", "me/x", Some(&f), None, NOW, false);
    assert!(e.get("ci").is_none() && e.get("prs_need_you").is_none());
    assert_eq!(e["issues_for_you"], 3);
    // A repository with none of the triage labels: not a triage repository, counts 0.
    let mut f = facts();
    f.labels = [None; 4];
    let e = repos::entry("r2", "me/x", Some(&f), None, NOW, false);
    assert_eq!(e["labels"]["triage"], false);
    assert_eq!(e["labels"]["ready_for_human"], 0);
    assert_eq!(e["issues_for_you"], 2, "only the assigned ones");
}

#[test]
fn a_default_branch_that_is_not_main_is_followed() {
    let mut f = facts();
    f.default_branch = Some("trunk".into());
    let e = repos::entry("r0", "me/app", Some(&f), Some(&runs()), NOW, false);
    assert_eq!(e["ci"]["main"], "unknown", "no run on trunk");
    assert_eq!(e["ci"]["branch_name"], "feat/github-tab");
}

#[test]
fn names_and_branches_are_cut_to_the_boards_limits() {
    let long = "x".repeat(60);
    let mut r = runs();
    if let Some(first) = r.first_mut() {
        first.branch = long.clone();
    }
    let e = repos::entry("r0", &format!("me/{long}"), None, Some(&r), NOW, false);
    assert_eq!(e["name"].as_str().unwrap().len(), board_slots::GITHUB_REPO);
    assert_eq!(
        e["ci"]["branch_name"].as_str().unwrap().len(),
        board_slots::GITHUB_BRANCH
    );
}

#[test]
fn a_pull_request_whose_id_would_not_fit_the_board_is_left_out() {
    // `r0:` and 12 digits is the longest id the board keeps (15 bytes); it drops a longer one,
    // and a pull request it lists must be one a tap can name back.
    let mut f = facts();
    f.prs[0].number = 999_999_999_999;
    f.prs[1].number = 1_000_000_000_000;
    let e = repos::entry("r0", "me/app", Some(&f), None, NOW, false);
    let ids: Vec<_> = e["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["r0:999999999999", "r0:37"]);
    assert_eq!(ids[0].len(), board_slots::GITHUB_PR_ID);
}

// ---- the source: a fake web door -------------------------------------------------------------

#[derive(Debug, Clone)]
struct Asked {
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

type Responder = Box<dyn Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync>;

struct Fake {
    asked: Mutex<Vec<Asked>>,
    responder: Mutex<Responder>,
}

impl Fake {
    fn new(r: impl Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            responder: Mutex::new(Box::new(r)),
        })
    }
    fn answer(&self, r: impl Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync + 'static) {
        *self.responder.lock().unwrap() = Box::new(r);
    }
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

impl WebGet for Fake {
    fn get(&self, _: &str, _: &[(&str, &str)], _: usize, _: Duration) -> Result<Vec<u8>, WebError> {
        Err(WebError::Failed("tests use call".into()))
    }
    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        let asked = Asked {
            method: request.method,
            url: request.url.to_owned(),
            headers: request
                .headers
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect(),
            body: request
                .body
                .map(|b| String::from_utf8_lossy(b).into_owned()),
        };
        self.asked.lock().unwrap().push(asked.clone());
        (self.responder.lock().unwrap())(&asked)
    }
}

fn ok(body: &Value) -> Result<WebReply, WebError> {
    Ok(WebReply {
        status: 200,
        headers: Vec::new(),
        body: body.to_string().into_bytes(),
    })
}

fn status(code: u16) -> Result<WebReply, WebError> {
    Ok(WebReply {
        status: code,
        headers: Vec::new(),
        body: Vec::new(),
    })
}

pub(super) fn calendar() -> Value {
    json!({"data": {"viewer": {"login": "octo", "contributionsCollection": {
        "contributionCalendar": {"totalContributions": 3, "weeks": [
            {"contributionDays": [
                {"contributionCount": 1, "contributionLevel": "FIRST_QUARTILE"},
                {"contributionCount": 2, "contributionLevel": "SECOND_QUARTILE"}]}]}}}}})
}

fn github_says(a: &Asked) -> Result<WebReply, WebError> {
    let body = a.body.as_deref().unwrap_or("");
    if a.url.ends_with("/graphql") && body.contains("repository(owner") {
        if body.contains("private") {
            return ok(
                &json!({"data": {"repository": null}, "errors": [{"message": "not found"}]}),
            );
        }
        return ok(&repo_reply());
    }
    if a.url.ends_with("/graphql") {
        return ok(&calendar());
    }
    if a.url.contains("/search/issues") {
        return ok(&json!({"total_count": 2}));
    }
    if a.url.contains("/actions/runs") {
        return ok(&runs_reply());
    }
    if a.url.contains("/users/me/settings/billing/usage") || a.url.contains("/organizations/") {
        return ok(&usage_reply());
    }
    if a.url.ends_with("/users/me") {
        return ok(&json!({"login": "me", "type": "User"}));
    }
    if a.url.ends_with("/users/corp") {
        return ok(&json!({"login": "corp", "type": "Organization"}));
    }
    status(404)
}

fn source(web: &Arc<Fake>, clock: &Arc<FakeClock>, repos: &[&str]) -> Github {
    Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: repos.iter().map(|r| (*r).to_owned()).collect(),
            actions_included_minutes: Some(3000),
            minutes: true,
            firmware_repo: "me/app".into(),
            ..GithubConfig::default()
        },
        web.clone(),
        clock.clone(),
    )
}

fn read(gh: &Github) -> Value {
    Value::Object(gh.read())
}

#[test]
fn a_read_has_the_repos_the_minutes_and_the_older_lists() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let out = read(&source(&web, &clock, &["me/app", "me/private"]));
    let repos = out["repos"].as_array().unwrap();
    assert_eq!(repos.len(), 2);
    assert_eq!(repos[0]["id"], "r0");
    assert_eq!(repos[0]["prs_need_you"], 3);
    assert_eq!(repos[0]["firmware"], json!({"latest": "0.4.12"}));
    // The repository GitHub says it can't read: its name and CI only, no counts.
    assert_eq!(repos[1]["name"], "private");
    assert!(repos[1].get("prs").is_none() && repos[1].get("labels").is_none());
    assert!(repos[1].get("ci").is_some());
    assert_eq!(
        out["minutes"],
        json!({"github": {"used": 1240, "included": 3000}})
    );
    // The list an older board draws, from the same runs (no second request per repository).
    assert_eq!(
        out["ci"],
        json!([{"repo": "app", "status": "running"}, {"repo": "private", "status": "running"}])
    );
    assert!(
        web.asked()
            .iter()
            .all(|a| !a.url.contains("/actions/runs?per_page=1&"))
    );
}

#[test]
fn every_request_has_the_token_in_a_header_only_and_the_query_is_a_post_to_graphql() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let _ = read(&source(&web, &clock, &["me/app"]));
    for a in web.asked() {
        assert!(a.url.starts_with("https://api.github.com/"), "{}", a.url);
        assert!(!a.url.contains(TOKEN) && !a.body.clone().unwrap_or_default().contains(TOKEN));
        assert_eq!(
            a.headers
                .iter()
                .find(|(n, _)| n == "Authorization")
                .map(|(_, v)| v.as_str()),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        if a.url.ends_with("/graphql") {
            assert!(matches!(a.method, Method::Post));
        }
    }
}

#[test]
fn a_tap_on_a_pull_request_is_looked_up_and_the_url_is_built_here() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = source(&web, &clock, &["me/app"]);
    assert_eq!(gh.pr_url("r0:41"), None, "nothing is known before a read");
    let _ = read(&gh);
    assert_eq!(
        gh.pr_url("r0:41").as_deref(),
        Some("https://github.com/me/app/pull/41"),
        "built from the configured repository, not the url GitHub's reply carried"
    );
    assert_eq!(
        gh.pr_url("r0:37").as_deref(),
        Some("https://github.com/me/app/pull/37")
    );
    for unknown in ["r0:36", "r1:41", "r0:41 ", "pr:r0:41", "../x", ""] {
        assert_eq!(gh.pr_url(unknown), None, "{unknown:?}");
    }
}

#[test]
fn the_table_follows_the_last_message() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = source(&web, &clock, &["me/app"]);
    let _ = read(&gh);
    assert!(gh.pr_url("r0:41").is_some());
    // The pull request is gone from GitHub's list: a later tap on it is "unknown".
    web.answer(|a| {
        let mut r = github_says(a);
        if a.body
            .as_deref()
            .is_some_and(|b| b.contains("repository(owner"))
            && let Ok(reply) = &mut r
        {
            let mut v = repo_reply();
            v["data"]["repository"]["pullRequests"]["nodes"] = json!([]);
            reply.body = v.to_string().into_bytes();
        }
        r
    });
    clock.advance(300.0);
    let _ = read(&gh);
    assert_eq!(gh.pr_url("r0:41"), None);
}

#[test]
fn minutes_are_asked_once_an_hour_and_a_refusal_only_leaves_them_out() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = source(&web, &clock, &["me/app"]);
    let usage = |web: &Arc<Fake>| {
        web.asked()
            .iter()
            .filter(|a| a.url.contains("billing/usage"))
            .count()
    };
    let _ = read(&gh);
    assert_eq!(usage(&web), 1);
    for _ in 0..10 {
        clock.advance(300.0); // five-minute rounds: no new minutes request inside the hour
        let _ = read(&gh);
    }
    assert_eq!(usage(&web), 1);
    clock.advance(1200.0);
    let _ = read(&gh);
    assert_eq!(usage(&web), 2, "past the hour it is asked again");
    let path = web
        .asked()
        .into_iter()
        .find(|a| a.url.contains("billing/usage"))
        .unwrap()
        .url;
    assert_eq!(
        path,
        "https://api.github.com/users/me/settings/billing/usage?year=2026&month=12"
    );

    // The hourly read fails for a while: the last number stays, for hours, not for ever.
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let failing = down.clone();
    let (web, clock) = (
        Fake::new(move |a| {
            if a.url.contains("billing/usage") && failing.load(std::sync::atomic::Ordering::SeqCst)
            {
                status(502)
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(NOW),
    );
    let gh = source(&web, &clock, &["me/app"]);
    let first = read(&gh)["minutes"].clone();
    down.store(true, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..5 {
        clock.advance(3700.0);
        assert_eq!(read(&gh)["minutes"], first);
    }
    clock.advance(3700.0);
    assert!(read(&gh).get("minutes").is_none());
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    clock.advance(3700.0);
    assert_eq!(read(&gh)["minutes"], first);

    // A new month is asked about at once, and a refusal then waits its hour like any other.
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = source(&web, &clock, &["me/app"]);
    let asked = || {
        web.asked()
            .iter()
            .filter(|a| a.url.contains("billing/usage"))
            .count()
    };
    read(&gh);
    clock.advance(1800.0);
    read(&gh);
    assert_eq!(asked(), 1);
    let new_year = 1_798_761_600.0; // 2027-01-01T00:00:00Z
    clock.advance_wall(new_year - clock.now());
    assert!(
        read(&gh).get("minutes").is_some(),
        "not hidden until the hour is over"
    );
    read(&gh);
    assert_eq!(asked(), 2);

    // A token that may not read billing: no meter, and everything else is still there.
    let (web, clock) = (
        Fake::new(|a| {
            if a.url.contains("billing/usage") {
                status(403)
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(NOW),
    );
    let out = read(&source(&web, &clock, &["me/app"]));
    assert!(out.get("minutes").is_none() && out.get("repos").is_some());
}

#[test]
fn an_organization_is_read_through_its_own_endpoint_and_the_owner_can_be_chosen() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: vec!["me/app".into()],
            minutes_owner: "corp".into(),
            minutes: true,
            ..GithubConfig::default()
        },
        web.clone(),
        clock.clone(),
    );
    let out = read(&gh);
    assert_eq!(
        out["minutes"],
        json!({"github": {"used": 1240}}),
        "no allowance set: no `included`"
    );
    assert!(
        web.asked().iter().any(|a| a
            .url
            .starts_with("https://api.github.com/organizations/corp/settings/billing/usage?year="))
    );
}

#[test]
fn contributions_can_be_left_out_but_the_user_stays() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: vec!["me/app".into()],
            show_contributions: false,
            ..GithubConfig::default()
        },
        web.clone(),
        clock.clone(),
    );
    let out = read(&gh);
    assert_eq!(out["user"], "octo");
    assert!(
        ["total", "streak", "weeks"]
            .iter()
            .all(|k| out.get(*k).is_none())
    );
    assert!(out.get("repos").is_some() && out.get("counts").is_some());
}

#[test]
fn six_repositories_are_kept_and_the_older_list_has_four() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let list = ["a/1", "a/2", "a/3", "a/4", "a/5", "a/6", "a/7"];
    let out = read(&source(&web, &clock, &list));
    assert_eq!(out["repos"].as_array().unwrap().len(), 6);
    assert_eq!(out["ci"].as_array().unwrap().len(), 4);
    assert_eq!(out["repos"][5]["id"], "r5");
}

/// The settings window lists `github.repos` as the feed reads them (`config::github`): the same
/// repositories, so a name past 100 characters a side or written with a space is left out of
/// both, and the feed asks for exactly the ones the window shows.
#[test]
fn the_window_and_the_feed_agree_on_the_repositories() {
    let long = format!("{}/{}", "o".repeat(100), "n".repeat(100));
    let text = format!(
        "[github]\nrepos = [\"me/app\", \"{}/x\", \" me/site\", \"{long}\", \"a..b/c\"]\n",
        "o".repeat(101)
    );
    let cfg = bureau_core::config::parse(&text).unwrap();
    let window = bureau_core::settings::SettingsView::new(&cfg, false).0["github.repos"].clone();
    assert_eq!(window, json!(["me/app", long]));
    let mut notes = Vec::new();
    let section = cfg.github(&mut notes).unwrap();
    assert_eq!(notes.len(), 3, "{notes:?}");
    let config = GithubConfig::from_section(section, Token::new(TOKEN), &mut notes);
    assert_eq!(notes.len(), 3, "a token: nothing more to say");
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let out = read(&Github::new(config, web.clone(), clock.clone()));
    assert_eq!(out["repos"].as_array().unwrap().len(), 2, "{out}");
}

// ---- the message, snapshotted --------------------------------------------------------------------

/// With the new fields.
#[test]
fn snapshot_of_the_message_with_repos_and_minutes() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let out = read(&source(&web, &clock, &["me/app", "me/private"]));
    insta::assert_json_snapshot!("github_message_with_repos_and_minutes", out);
}

/// Without them (no repositories listed, as for a companion before the overview): the message an
/// older board draws, unchanged.
// ---- minutes are opt-in; a refused billing request is local; the worst case fits --------------

#[test]
fn minutes_are_not_asked_for_unless_the_config_says_so() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(NOW));
    let gh = Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: vec!["me/app".into()],
            ..GithubConfig::default()
        },
        web.clone(),
        clock.clone(),
    );
    let out = read(&gh);
    assert!(out.get("minutes").is_none() && out.get("repos").is_some());
    assert!(
        web.asked()
            .iter()
            .all(|a| !a.url.contains("billing") && !a.url.contains("/users/me")),
        "no account lookup and no billing request by default"
    );
}

#[test]
fn a_401_on_the_account_or_billing_request_hides_the_meter_and_nothing_else() {
    for refused in ["/users/me", "billing/usage"] {
        let (web, clock) = (
            Fake::new(move |a| {
                if a.url.contains(refused) && !a.url.ends_with("/graphql") {
                    status(401)
                } else {
                    github_says(a)
                }
            }),
            FakeClock::at(NOW),
        );
        let gh = source(&web, &clock, &["me/app"]);
        let out = read(&gh);
        assert!(out.get("minutes").is_none(), "{refused}: no meter");
        assert_eq!(
            out["repos"][0]["prs_need_you"], 3,
            "{refused}: the tab is still read"
        );
        clock.advance(600.0);
        let again = read(&gh);
        assert_eq!(
            again["repos"][0]["prs_need_you"], 3,
            "{refused}: and still, later"
        );
        assert!(
            web.asked()
                .iter()
                .filter(|a| a.url.ends_with("/graphql"))
                .count()
                > 2,
            "{refused}: the feed was not switched off"
        );
    }
}

#[test]
fn a_pull_request_address_is_made_from_a_valid_repository_and_a_number_only() {
    assert_eq!(
        pr_link("me/app", 41).as_deref(),
        Some("https://github.com/me/app/pull/41")
    );
    for bad in [
        "../x/y",
        "me/app/extra",
        "me/a b",
        "me/app?x=1",
        "",
        "me/",
        "evil.example@me/app",
    ] {
        assert_eq!(pr_link(bad, 1), None, "{bad}");
    }
    assert_eq!(pr_link("me/app", 0), None);
}

#[test]
fn huge_counts_are_capped_and_a_sum_cannot_overflow() {
    let big = json!(u64::MAX);
    let mut v = repo_reply();
    v["data"]["mine"]["issueCount"] = big.clone();
    v["data"]["reviews"]["issueCount"] = big.clone();
    v["data"]["other"]["issueCount"] = big.clone();
    v["data"]["repository"]["open"]["totalCount"] = big.clone();
    v["data"]["repository"]["assigned"]["totalCount"] = big.clone();
    v["data"]["repository"]["l0"]["issues"]["totalCount"] = big;
    let facts = repos::parse_repo(v.to_string().as_bytes(), "octo").unwrap();
    let e = repos::entry("r0", "me/app", Some(&facts), None, NOW, false);
    assert_eq!(e["prs_need_you"], 1_000_000_000u64);
    assert_eq!(e["issues_for_you"], 1_000_000_000u64);
    assert_eq!(e["labels"]["open"], 1_000_000_000u64);
    assert_eq!(e["labels"]["assigned"], 1_000_000_000u64);
    assert_eq!(e["labels"]["needs_triage"], 1_000_000_000u64);
}

/// Six repositories, three pull requests each, every long string full of characters JSON escapes,
/// the biggest numbers, twenty weeks, a meter: the message still fits one frame the board takes.
#[test]
fn the_worst_case_message_fits_one_frame() {
    let quotes = "\"".repeat(200);
    let nodes: Vec<Value> = (0..5)
        .map(|i| {
            json!({"number": 999_999_999u64 - i, "title": quotes, "isDraft": false,
                   "createdAt": iso(1), "reviewDecision": "CHANGES_REQUESTED",
                   "author": {"login": "octo"}, "reviewRequests": {"nodes": []},
                   "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}})
        })
        .collect();
    let mut reply = repo_reply();
    reply["data"]["repository"]["pullRequests"]["nodes"] = nodes.into();
    reply["data"]["repository"]["latestRelease"]["tagName"] = json!(format!("v{quotes}"));
    for key in ["open", "assigned"] {
        reply["data"]["repository"][key]["totalCount"] = json!(999_999_999_999u64);
    }
    let runs = json!({"workflow_runs": [
        run("in_progress", Value::Null, &quotes, 10),
        run("completed", json!("success"), "main", 20),
    ]});
    let (web, clock) = (
        Fake::new(move |a| {
            if a.url.ends_with("/graphql")
                && a.body
                    .as_deref()
                    .is_some_and(|b| b.contains("repository(owner"))
            {
                ok(&reply)
            } else if a.url.contains("/actions/runs") {
                ok(&runs)
            } else if a.url.contains("billing/usage") {
                ok(
                    &json!({"usageItems": [{"product": "actions", "unitType": "Minutes", "quantity": 1e18}]}),
                )
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(NOW),
    );
    let names: Vec<String> = (0..6)
        .map(|i| format!("me/{}{i}", "n".repeat(60)))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let gh = source(&web, &clock, &names);
    let out = read(&gh);
    assert_eq!(out["repos"].as_array().unwrap().len(), 6);
    assert_eq!(out["repos"][0]["prs"].as_array().unwrap().len(), 3);
    assert!(out.get("minutes").is_some() && out["weeks"].as_array().is_some());
    let frame = json!({"v": 1, "type": "github", "data": out}).to_string();
    assert!(
        frame.len() <= bureau_core::protocol::MAX_TEXT_FRAME,
        "{} bytes",
        frame.len()
    );
    println!(
        "worst-case github frame: {} of {} bytes",
        frame.len(),
        bureau_core::protocol::MAX_TEXT_FRAME
    );
}
