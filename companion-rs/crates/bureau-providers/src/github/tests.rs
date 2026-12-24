//! GitHub parsing, ETags, rate limits and the 401 stop, with recorded-shape replies and a fake
//! web door (never the real API).

use super::*;
use crate::web::fakes::FakeClock;
use std::sync::Mutex;

const LEVELS: [&str; 5] = [
    "NONE",
    "FIRST_QUARTILE",
    "SECOND_QUARTILE",
    "THIRD_QUARTILE",
    "FOURTH_QUARTILE",
];

/// A GraphQL reply for a list of daily counts, oldest first, split into weeks of 7.
fn calendar(counts: &[i64]) -> Value {
    let days: Vec<Value> = counts
        .iter()
        .map(|&c| json!({"contributionCount": c, "contributionLevel": LEVELS[c.min(4) as usize]}))
        .collect();
    let weeks: Vec<Value> = days
        .chunks(7)
        .map(|w| json!({"contributionDays": w}))
        .collect();
    json!({"data": {"viewer": {"login": "octo", "contributionsCollection": {
        "contributionCalendar": {"totalContributions": counts.iter().sum::<i64>(), "weeks": weeks}}}}})
}

// The tests write replies as JSON values; these read them the way the code reads a body.

fn parse_contributions(v: &Value) -> Result<Contributions, String> {
    super::parse_contributions(&crate::lenient::from_value(v))
}

fn total_count(v: &Value) -> Result<u64, String> {
    super::total_count(&crate::lenient::from_value(v))
}

#[test]
fn contributions_weeks_total_and_streak() {
    let mut counts = vec![0; 7];
    counts.extend([1, 2, 3, 4, 9, 0, 1, 2, 1, 1]);
    let out = parse_contributions(&calendar(&counts)).unwrap();
    assert_eq!((out.user.as_str(), out.total), ("octo", 24));
    assert_eq!(out.weeks, ["0000000", "1234401", "211"]); // last week is the short, current one
    assert_eq!(out.streak, 4); // 1, then 2 1 1
}

#[test]
fn streak_is_not_zero_before_todays_first_commit() {
    assert_eq!(
        parse_contributions(&calendar(&[1, 1, 1, 0]))
            .unwrap()
            .streak,
        3
    );
    assert_eq!(
        parse_contributions(&calendar(&[1, 1, 0, 0]))
            .unwrap()
            .streak,
        0
    );
}

#[test]
fn contributions_keep_only_the_last_20_weeks_and_junk_is_an_error_not_zeros() {
    let long = parse_contributions(&calendar(&[1; 7 * 53])).unwrap();
    assert_eq!(long.weeks.len(), 20);
    for junk in [
        Value::Null,
        json!({}),
        json!({"data": null}),
        json!({"data": {"viewer": null}}),
        json!({"data": {"viewer": {"login": "x"}}}),
    ] {
        assert!(parse_contributions(&junk).is_err(), "{junk}");
    }
    let e =
        parse_contributions(&json!({"errors": [{"message": "API rate limit\u{1b}[31m exceeded"}]}))
            .unwrap_err();
    assert!(e.contains("rate limit") && !e.contains('\u{1b}'), "{e}");
}

#[test]
fn a_total_count_must_be_a_count() {
    assert_eq!(total_count(&json!({"total_count": 3})), Ok(3));
    assert_eq!(total_count(&json!({"total_count": 0})), Ok(0));
    for bad in [
        json!({}),
        json!({"total_count": -1}),
        json!({"total_count": true}),
        json!({"total_count": "3"}),
        json!({"total_count": 1.5}),
        json!([]),
    ] {
        assert!(total_count(&bad).is_err(), "{bad}");
    }
}

#[test]
fn the_search_text_is_quoted_as_python_does() {
    assert_eq!(
        quote("is:open is:pr author:@me"),
        "is%3Aopen%20is%3Apr%20author%3A%40me"
    );
    assert_eq!(quote("a/b-c_d.e~"), "a/b-c_d.e~");
}

// ---- the web door the tests use ----------------------------------------------------------------

#[derive(Debug, Clone)]
struct Asked {
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

impl Asked {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type Responder = Box<dyn Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync>;

struct Fake {
    asked: Mutex<Vec<Asked>>,
    responder: Mutex<Responder>,
}

impl Fake {
    fn new(
        responder: impl Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            responder: Mutex::new(Box::new(responder)),
        })
    }
    fn answer(
        &self,
        responder: impl Fn(&Asked) -> Result<WebReply, WebError> + Send + Sync + 'static,
    ) {
        *self.responder.lock().unwrap() = Box::new(responder);
    }
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
    fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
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

fn status(code: u16, headers: &[(&str, &str)]) -> Result<WebReply, WebError> {
    Ok(WebReply {
        status: code,
        headers: headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
        body: Vec::new(),
    })
}

fn with_etag(mut reply: Result<WebReply, WebError>, etag: &str) -> Result<WebReply, WebError> {
    if let Ok(r) = &mut reply {
        r.headers.push(("etag".into(), etag.into()));
    }
    reply
}

const TOKEN: &str = "ghp_SECRETSECRETSECRET";

fn source(web: &Arc<Fake>, clock: &Arc<FakeClock>, repos: &[&str]) -> Github {
    Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: repos.iter().map(|r| (*r).to_owned()).collect(),
            ..GithubConfig::default()
        },
        web.clone(),
        clock.clone(),
    )
}

fn asks_for_a_repo(a: &Asked) -> bool {
    a.body.as_deref().unwrap_or("").contains("repository(owner")
}

/// What GitHub says: a calendar, counts by search, CI and facts by repo.
fn github_says(a: &Asked) -> Result<WebReply, WebError> {
    if asks_for_a_repo(a) {
        if a.body.as_deref().unwrap_or("").contains("broken") {
            return status(404, &[]);
        }
        return ok(&super::repos_tests::repo_reply());
    }
    if a.url.ends_with("/graphql") {
        return ok(&calendar(&[1, 2]));
    }
    if a.url.contains("/search/issues") {
        let n = if a.url.contains("author") { 3 } else { 1 };
        return with_etag(ok(&json!({"total_count": n})), "\"s1\"");
    }
    if a.url.contains("/repos/me/broken/") {
        return status(404, &[]);
    }
    with_etag(
        ok(&json!({"workflow_runs": [{"status": "completed", "conclusion": "success"}]})),
        "\"c1\"",
    )
}

// ---- reading -----------------------------------------------------------------------------------

#[test]
fn a_read_makes_the_payload_and_leaves_out_what_failed() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(1_000.0));
    let mut out = source(&web, &clock, &["me/app", "me/broken"]).read();
    let repos = out.remove("repos").unwrap();
    assert_eq!(repos[0]["prs_need_you"], json!(3));
    assert_eq!(repos[1], json!({"id": "r1", "name": "broken"}));
    assert_eq!(
        Value::Object(out),
        json!({
            "user": "octo", "total": 3, "streak": 2, "weeks": ["12"],
            "counts": {"prs": 3, "reviews": 1, "issues": 1},
            "ci": [{"repo": "app", "status": "success"}, {"repo": "broken", "status": "unknown"}],
        })
    );
}

#[test]
fn every_request_carries_the_token_in_a_header_and_nowhere_else() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    source(&web, &clock, &["me/app"]).read();
    let all = web.asked();
    assert_eq!(all.len(), 1 + 3 + 2);
    for a in &all {
        assert!(a.url.starts_with("https://api.github.com/"), "{}", a.url);
        assert_eq!(
            a.header("authorization"),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        assert!(
            !a.url.contains("SECRET") && !a.body.clone().unwrap_or_default().contains("SECRET")
        );
        assert_eq!(a.header("x-github-api-version"), Some("2022-11-28"));
    }
    assert_eq!(all[0].method, Method::Post);
    assert!(
        all[0]
            .body
            .as_deref()
            .unwrap()
            .contains("contributionCalendar")
    );
    assert_eq!(all[0].header("content-type"), Some("application/json"));
    assert!(
        all[1]
            .url
            .contains("/search/issues?per_page=1&q=is%3Aopen%20is%3Apr%20author%3A%40me")
    );
    assert!(all[4].url.contains("/repos/me/app/actions/runs?per_page="));
}

#[test]
fn bad_repos_are_left_out_and_the_older_ci_list_keeps_four() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let repos = ["a/1", "../x", "a/2", "nope", "a/3", "a/4", "a/5"];
    let out = source(&web, &clock, &repos).read();
    let names: Vec<_> = out["ci"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["repo"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["1", "2", "3", "4"]);
    assert!(web.asked().iter().all(|a| !a.url.contains("..")));
}

#[test]
fn no_repos_still_gives_the_chart_and_counts() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let out = source(&web, &clock, &[]).read();
    assert!(out.contains_key("user") && out.contains_key("counts") && !out.contains_key("ci"));
}

#[test]
fn nothing_works_without_a_token_and_the_capability_is_absent() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let none = Github::new(GithubConfig::default(), web.clone(), clock.clone());
    assert!(!none.available());
    let feed = GithubFeed::new(Arc::new(none));
    assert!(feed.capabilities().is_empty());
    let with = GithubFeed::new(Arc::new(source(&web, &clock, &[])));
    assert_eq!(with.capabilities(), vec!["github"]);
}

#[test]
fn the_feed_keeps_pythons_period_and_policy() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let p = GithubFeed::new(Arc::new(source(&web, &clock, &[]))).policy();
    assert_eq!(p.period, Duration::from_secs(300));
    assert!(p.always && !p.steady);
}

/// After the board forgot, the last message goes again without a request: its ages have grown by
/// the time since it was read, however often that happens.
#[test]
fn a_remembered_message_has_aged() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(1_000.0));
    let mut feed = GithubFeed::new(Arc::new(source(&web, &clock, &["me/app"])));
    feed.round(&bureau_core::feed::Round::default())
        .map(|r| r.message)
        .unwrap();
    let asked = web.count();
    let message = |ci: u64, pr: u64, commit: u64| {
        let v = json!({
            "total": 3,
            "repos": [
                {"id": "r0", "name": "app", "ci": {"main": "success", "age_s": ci},
                 "prs": [{"id": "r0:7", "number": 7, "age_s": pr}], "last_commit_age_s": commit},
                {"id": "r1", "name": "bare"},
            ],
        });
        v.as_object().unwrap().clone()
    };
    clock.advance(90.5);
    let once = feed.remembered(&message(240, 7200, 999_999_950));
    assert_eq!(once, message(330, 7290, 1_000_000_000), "capped");
    clock.advance(30.5);
    assert_eq!(feed.remembered(&once), message(361, 7321, 1_000_000_000));
    assert_eq!(web.count(), asked, "nothing was asked");
}

// ---- ETags -------------------------------------------------------------------------------------

#[test]
fn a_304_keeps_the_value_and_only_the_rest_parts_are_conditional() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    assert!(
        web.asked()
            .iter()
            .all(|a| a.header("if-none-match").is_none())
    );

    web.answer(|a| {
        if a.url.ends_with("/graphql") {
            github_says(a)
        } else {
            status(304, &[])
        }
    });
    clock.advance(300.0);
    let second = gh.read();
    assert_eq!(first, second, "a 304 gives the held values back");
    let asked = web.asked();
    let again = &asked[6..];
    assert_eq!(again.len(), 6);
    assert!(
        again[0].header("if-none-match").is_none() && again[5].header("if-none-match").is_none(),
        "GraphQL is never conditional"
    );
    assert_eq!(again[1].header("if-none-match"), Some("\"s1\""));
    assert_eq!(again[4].header("if-none-match"), Some("\"c1\""));
}

#[test]
fn a_changed_reply_replaces_the_held_one_and_its_etag() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &[]);
    gh.read();
    web.answer(|a| {
        if a.url.ends_with("/graphql") {
            ok(&calendar(&[1]))
        } else {
            with_etag(ok(&json!({"total_count": 9})), "\"s2\"")
        }
    });
    clock.advance(300.0); // a round later: nothing read less than a minute ago is asked again
    let out = gh.read();
    assert_eq!(out["counts"]["prs"], json!(9));
    web.answer(|_| status(304, &[]));
    clock.advance(300.0);
    gh.read();
    assert_eq!(
        web.asked().last().unwrap().header("if-none-match"),
        Some("\"s2\"")
    );
}

#[test]
fn a_304_for_something_never_held_is_a_failure_not_a_value() {
    let (web, clock) = (Fake::new(|_| status(304, &[])), FakeClock::at(0.0));
    let out = source(&web, &clock, &["me/app"]).read();
    assert!(!out.contains_key("counts"));
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "unknown"}]));
}

// ---- a refused token ---------------------------------------------------------------------------

#[test]
fn a_401_stops_the_feed_after_one_request_and_it_stays_stopped() {
    let (web, clock) = (Fake::new(|_| status(401, &[])), FakeClock::at(0.0));
    let gh = source(&web, &clock, &["me/app"]);
    // Nothing is known: only the repository's name, its CI "unknown" (never a made-up success).
    let nothing = json!({"ci": [{"repo": "app", "status": "unknown"}],
                         "repos": [{"id": "r0", "name": "app"}]});
    assert_eq!(Value::Object(gh.read()), nothing);
    assert_eq!(
        web.count(),
        1,
        "the other parts are not tried with a refused token"
    );
    for _ in 0..5 {
        clock.advance(300.0);
        assert_eq!(Value::Object(gh.read()), nothing);
    }
    assert_eq!(web.count(), 1, "no retry, however many rounds pass");
}

#[test]
fn a_refused_token_and_a_failing_service_are_reported_beside_what_is_kept() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &[]);
    let first = gh.read();
    assert_eq!(gh.trouble(), None);
    web.answer(|_| status(500, &[]));
    clock.advance(300.0);
    assert_eq!(gh.read(), first, "the held values still show");
    let why = gh.trouble().expect("the failure is reported");
    assert!(why.starts_with("failing: "), "{why}");
    assert!(!why.contains("ghp_") && !why.contains("Bearer"), "{why}");
    web.answer(github_says);
    clock.advance(300.0);
    gh.read();
    assert_eq!(gh.trouble(), None, "it worked again");

    let (web, clock) = (Fake::new(|_| status(401, &[])), FakeClock::at(0.0));
    let gh = source(&web, &clock, &["me/app"]);
    gh.read();
    assert!(gh.trouble().is_some_and(|t| t.contains("refused")));
}

#[test]
fn a_401_in_the_middle_stops_the_rest_but_keeps_what_was_read() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &[]);
    let first = gh.read();
    web.answer(|a| {
        if a.url.contains("review-requested") || a.url.contains("review%2Drequested") {
            status(401, &[])
        } else {
            github_says(a)
        }
    });
    clock.advance(300.0);
    let before = web.count();
    let out = gh.read();
    // graphql and "prs" were asked, then "reviews" was refused and "issues" was not asked.
    assert_eq!(web.count() - before, 3);
    assert_eq!(
        out, first,
        "the held values still show (they are under an hour old)"
    );
}

// ---- rate limits -------------------------------------------------------------------------------

#[test]
fn no_quota_left_holds_everything_back_until_the_reset_and_values_stay() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(10_000.0));
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    web.answer(|_| {
        status(
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "10120"),
            ],
        )
    });
    clock.advance(300.0); // wall 10300: the reset below is in the past, so a 1 s hold only
    gh.read();
    let used = web.count();
    // the first limited reply held the feed back; a later round (after the hold) asks again
    web.answer(github_says);
    clock.advance(2.0);
    assert_eq!(gh.read(), first);
    assert!(web.count() > used);
}

#[test]
fn a_limit_in_the_future_is_waited_out_without_asking() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(10_000.0));
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    web.answer(|_| status(429, &[("retry-after", "120")]));
    clock.advance(300.0);
    let before = web.count();
    assert_eq!(gh.read(), first, "the last good values show");
    assert_eq!(
        web.count() - before,
        1,
        "one request found the limit, the rest were not asked"
    );
    for secs in [60.0, 50.0] {
        clock.advance(secs);
        gh.read();
        assert_eq!(web.count() - before, 1, "still inside the 120 s");
    }
    web.answer(github_says);
    clock.advance(30.0);
    gh.read();
    assert!(
        web.count() - before > 1,
        "asked again once the wait is over"
    );
}

#[test]
fn the_last_request_of_a_quota_holds_until_the_reset() {
    let (web, clock) = (
        Fake::new(|a| {
            let mut r = github_says(a)?;
            r.headers.push(("x-ratelimit-remaining".into(), "0".into()));
            r.headers.push(("x-ratelimit-reset".into(), "1600".into()));
            Ok(r)
        }),
        FakeClock::at(1_000.0),
    );
    let gh = source(&web, &clock, &[]);
    let first = gh.read();
    assert_eq!(
        web.count(),
        1,
        "the first reply said nothing is left: the counts are not asked"
    );
    assert!(first.contains_key("user") && !first.contains_key("counts"));
    clock.advance(300.0);
    gh.read();
    assert_eq!(web.count(), 1);
    clock.advance(301.0); // past the reset
    gh.read();
    assert!(web.count() > 1);
}

/// A bare 403 is one request the token may not make (a private repository): that part fails and
/// the next one is asked at once, instead of the whole feed being held back.
#[test]
fn a_plain_403_fails_only_its_own_part() {
    let (web, clock) = (
        Fake::new(|a| {
            if a.url.contains("/repos/me/private/") {
                status(403, &[("x-ratelimit-remaining", "4000")])
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(0.0),
    );
    let gh = source(&web, &clock, &["me/private", "me/app"]);
    let out = gh.read();
    assert_eq!(
        web.count(),
        1 + 3 + 2 * 2,
        "the chart, the searches, and both repos: nothing was held back"
    );
    assert_eq!(out["counts"]["prs"], json!(3));
    assert_eq!(
        out["ci"],
        json!([
            {"repo": "private", "status": "unknown"},
            {"repo": "app", "status": "success"}
        ])
    );
}

/// The secondary limit: a 403 whose body says so holds the feed back for `DEFAULT_HOLD_S`.
#[test]
fn a_403_that_names_the_secondary_rate_limit_holds_the_feed_back() {
    let (web, clock) = (
        Fake::new(|a| {
            if a.url.contains("/search/") {
                Ok(WebReply {
                    status: 403,
                    body:
                        br#"{"message":"You have exceeded a Secondary Rate Limit. Please wait."}"#
                            .to_vec(),
                    ..WebReply::default()
                })
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(0.0),
    );
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    assert_eq!(
        web.count(),
        1 + 1,
        "the contribution chart, then the first search: refused, and nothing after it is asked"
    );
    assert!(first.contains_key("user") && !first.contains_key("counts"));
    assert_eq!(first["ci"], json!([{"repo": "app", "status": "unknown"}]));

    // Rounds inside the hold ask nothing at all (values are served from what is held).
    clock.advance(DEFAULT_HOLD_S - 1.0);
    let held = gh.read();
    assert_eq!(web.count(), 2, "still held");
    assert_eq!(held["user"], first["user"]);

    // Once it is over, everything is asked again.
    web.answer(github_says);
    clock.advance(2.0);
    let out = gh.read();
    assert_eq!(out["counts"]["prs"], json!(3));
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "success"}]));
}

#[test]
fn a_403_with_a_retry_after_still_waits_as_long_as_it_says() {
    let (web, clock) = (
        Fake::new(|_| status(403, &[("retry-after", "200")])),
        FakeClock::at(0.0),
    );
    let gh = source(&web, &clock, &[]);
    gh.read();
    assert_eq!(web.count(), 1);
    clock.advance(DEFAULT_HOLD_S + 10.0); // past the default, inside the 200 s
    gh.read();
    assert_eq!(web.count(), 1, "the header's wait, not the default one");
}

// ---- held values -------------------------------------------------------------------------------

/// Reconnect storms: a board that comes back several times in a minute is given the values read
/// a moment ago, not a new round of requests (and a new round of the quota) each time.
#[test]
fn what_was_read_less_than_a_minute_ago_is_served_without_asking() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    assert_eq!(web.count(), 1 + 3 + 2);
    for _ in 0..5 {
        clock.advance(10.0);
        assert_eq!(gh.read(), first, "the same values");
    }
    assert_eq!(web.count(), 6, "50 s after the read: nothing was asked");
    clock.advance(FRESH_S - 50.0 - 0.5);
    gh.read();
    assert_eq!(web.count(), 6, "59.5 s: still held");
    clock.advance(1.0);
    gh.read();
    assert_eq!(web.count(), 12, "past the minute everything is asked again");
}

/// Only what was read is held: a part that failed is asked again on the next round.
#[test]
fn a_part_that_failed_is_not_held() {
    let (web, clock) = (
        Fake::new(|a| {
            if a.url.contains("/repos/me/app/") {
                status(500, &[])
            } else {
                github_says(a)
            }
        }),
        FakeClock::at(0.0),
    );
    let gh = source(&web, &clock, &["me/app"]);
    gh.read();
    assert_eq!(web.count(), 6);
    clock.advance(10.0);
    let out = gh.read();
    assert_eq!(web.count(), 7, "only the failed CI row was asked again");
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "unknown"}]));
}

// ---- what the board is sent --------------------------------------------------------------------

#[test]
fn the_user_and_repo_are_clipped_to_what_the_board_keeps() {
    let web = Fake::new(|a| {
        if a.url.ends_with("/graphql") {
            let mut c = calendar(&[1]);
            c["data"]["viewer"]["login"] = json!(format!("{}\u{1b}[31m", "u".repeat(60)));
            return ok(&c);
        }
        github_says(a)
    });
    let clock = FakeClock::at(0.0);
    let long = "r".repeat(60);
    let out = source(&web, &clock, &[&format!("me/{long}")]).read();
    assert_eq!(out["user"], json!("u".repeat(39)));
    assert_eq!(out["ci"][0]["repo"], json!("r".repeat(31)));
    // Whole characters only: a cut never lands inside one.
    let c = parse_contributions(&json!({"data": {"viewer": {
        "login": "é".repeat(30),
        "contributionsCollection": {"contributionCalendar": {"totalContributions": 0, "weeks": []}}
    }}}))
    .unwrap();
    assert_eq!(c.user, "é".repeat(19));
}

#[test]
fn hold_for_reads_the_headers() {
    let reply = |code: u16, h: &[(&str, &str)]| status(code, h).unwrap();
    assert_eq!(hold_for(&reply(200, &[]), 0.0), None);
    assert_eq!(
        hold_for(&reply(200, &[("x-ratelimit-remaining", "4999")]), 0.0),
        None
    );
    assert_eq!(hold_for(&reply(429, &[]), 0.0), Some(60.0));
    assert_eq!(
        hold_for(&reply(403, &[("retry-after", "30")]), 0.0),
        Some(30.0)
    );
    assert_eq!(
        hold_for(&reply(200, &[("retry-after", "30")]), 0.0),
        None,
        "only on an error"
    );
    let spent = [
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "1100"),
    ];
    assert_eq!(hold_for(&reply(200, &spent), 1000.0), Some(100.0));
    assert_eq!(
        hold_for(&reply(200, &spent), 2000.0),
        Some(1.0),
        "a reset in the past"
    );
    let far = [
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "999999"),
    ];
    assert_eq!(
        hold_for(&reply(200, &far), 0.0),
        Some(3600.0),
        "never more than an hour"
    );
    assert_eq!(
        hold_for(&reply(200, &[("x-ratelimit-remaining", "0")]), 0.0),
        Some(60.0)
    );
    assert_eq!(hold_for(&reply(403, &[("retry-after", "junk")]), 0.0), None);
}

// ---- failures ----------------------------------------------------------------------------------

#[test]
fn a_failed_part_keeps_its_last_value_for_an_hour_and_then_goes() {
    let (web, clock) = (Fake::new(github_says), FakeClock::at(0.0));
    let gh = source(&web, &clock, &["me/app"]);
    let first = gh.read();
    web.answer(|_| Err(WebError::Failed("couldn't reach api.github.com".into())));
    clock.advance(300.0);
    assert_eq!(gh.read(), first);
    clock.advance(3300.0); // 3600 s after the good read: still kept
    assert_eq!(gh.read(), first);
    clock.advance(1.0);
    let out = gh.read();
    assert!(!out.contains_key("user") && !out.contains_key("counts"));
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "unknown"}]));
}

#[test]
fn a_reply_that_is_not_json_or_has_no_calendar_is_a_failure() {
    let (web, clock) = (
        Fake::new(|a| {
            if a.url.ends_with("/graphql") {
                ok(&json!({"errors": [{"message": "Resource protected by SAML"}]}))
            } else {
                Ok(WebReply {
                    status: 200,
                    body: b"<html>".to_vec(),
                    ..WebReply::default()
                })
            }
        }),
        FakeClock::at(0.0),
    );
    let out = source(&web, &clock, &["me/app"]).read();
    assert!(!out.contains_key("user") && !out.contains_key("counts"));
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "unknown"}]));
}

// ---- config ------------------------------------------------------------------------------------

#[test]
fn a_section_without_a_token_says_so_and_never_shows_it() {
    let mut notes = Vec::new();
    let cfg = GithubConfig::from_section(Default::default(), Token::new(""), &mut notes);
    assert!(cfg.repos.is_empty() && cfg.token.is_empty());
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("no token") && notes[0].contains("$BUREAU_GITHUB_TOKEN"));
    let cfg = GithubConfig::from_section(Default::default(), Token::new("ghp_x"), &mut notes);
    assert_eq!(notes.len(), 1);
    assert!(!format!("{cfg:?}").contains("ghp_"));
}

// ---- typed reading of odd replies ----------------------------------------------------------------

/// Straight from bytes, as a reply arrives: unknown fields are skipped and a part of the wrong
/// type is left out, never a failure of the rest.
#[test]
fn a_reply_with_odd_shapes_and_extra_fields_is_still_read() {
    let body = br##"{"extensions": {"cost": [1, {"a": null}]}, "data": {"viewer": {
        "login": 12345, "avatarUrl": "x",
        "contributionsCollection": {"startedAt": "t", "contributionCalendar": {
            "totalContributions": 7.9, "colors": ["#fff"],
            "weeks": [{"contributionDays": [3, {"contributionCount": 2, "contributionLevel": "FOURTH_QUARTILE"}]},
                      "junk",
                      {"contributionDays": [{"contributionCount": "5", "contributionLevel": 9}, {"contributionCount": 1.5}]}]}}}}}"##;
    let reply: GraphqlReply = lenient::from_slice(body).unwrap();
    let c = super::parse_contributions(&reply).unwrap();
    assert_eq!(c.user, "12345", "a number login reads as itself");
    assert_eq!(c.total, 7, "the way Python's int() cuts");
    // A day that isn't an object is a day with nothing; a count that isn't a number is 0.
    assert_eq!(c.weeks, ["04", "", "00"]);
    assert_eq!(c.streak, 1, "1.5 reads as 1, after a 0");
    // Not JSON at all is still a failure, with the one text.
    let e = reply_of::<GraphqlReply>(b"<html>").unwrap_err();
    assert_eq!(e, "GitHub sent a reply that isn't JSON");
    // A root that isn't an object has nothing in it.
    let none: SearchReply = lenient::from_slice(b"[1, 2]").unwrap();
    assert!(super::total_count(&none).is_err());
}

#[test]
fn scrub_removes_every_copy_of_the_token_and_leaves_other_bodies_alone() {
    let body = br#"{"message":"bad ghp_abc, really ghp_abc"}"#;
    let got = scrub(body, b"ghp_abc");
    assert_eq!(
        got.as_ref(),
        br#"{"message":"bad <token>, really <token>"}"#.as_slice()
    );
    assert!(matches!(
        scrub(b"nothing here", b"ghp_abc"),
        std::borrow::Cow::Borrowed(_)
    ));
    assert!(matches!(
        scrub(b"anything", b""),
        std::borrow::Cow::Borrowed(_)
    ));
}
