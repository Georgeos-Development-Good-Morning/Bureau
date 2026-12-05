//! GitHub: the GitHub tab (`[github]` with a token), sent as `github`, and "open this pull
//! request" (`github` actions), opened in the browser by the OS's own URL opener — not the
//! shortcut runner, so it works wherever GitHub is configured and the OS can open a page.
//!
//! The source (its held values, ETags and rate-limit state) and the handler's allowance outlive a
//! session.

use std::sync::Arc;
use std::time::Duration;

use bureau_core::actions::{ActionError, ActionKind};
use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::secrets;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use governor::{DefaultDirectRateLimiter, Quota};

use super::{Integration, Outside, Report};
use crate::dispatch::{Acting, ActionHandler};
use crate::github::{Github, GithubConfig, GithubFeed};
use crate::lane::{ACTION_TIMEOUT, Lane};
use crate::shortcut::UrlOpener;
use crate::web::Service;

const NAME: &str = "GitHub";

pub struct GithubIntegration {
    github: Arc<Github>,
    handler: Arc<GithubHandler>,
}

impl GithubIntegration {
    /// On with `[github]` and a token (looked up only when the section is there), with what it
    /// reads. Only whether the token is saved is said.
    pub fn report(cfg: &Config, outside: &Outside) -> Report {
        plan(cfg, outside).0
    }

    /// `[github]` with a token; absent otherwise, as in Python (no `github` capability).
    /// Anything wrong with the settings is logged here.
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let (report, config) = plan(cfg, outside);
        report.log_warnings();
        let Some(config) = config else {
            return (report, None);
        };
        match outside.internet.web(Service::Github) {
            Ok((web, clock)) => {
                let github = Arc::new(Github::new(config, web, clock));
                (report, Some(Self::of(github, outside.os.urls.clone())))
            }
            Err(why) => (report.failed(why), None),
        }
    }

    /// Over a source built some other way; `opener` None: "open" is "not supported".
    pub fn of(github: Arc<Github>, opener: Option<Arc<dyn UrlOpener>>) -> Self {
        Self {
            handler: Arc::new(GithubHandler::new(github.clone(), opener)),
            github,
        }
    }
}

impl Integration for GithubIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let github = self.github.clone();
        vec![(
            spec(move || Box::new(GithubFeed::new(github.clone()))),
            Refresher::new(),
        )]
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }
}

/// `github` actions, `pr:<id>`: opens that pull request in the browser. Only the id comes from
/// the board; the URL is the one the GitHub source built for it from the configured repository
/// and the pull request's number, so an id the last message did not list is refused ("unknown
/// id") and nothing the board sent is ever opened. One pull request opened a second, whoever
/// asks; one worker.
pub struct GithubHandler {
    github: Arc<Github>,
    opener: Option<Arc<dyn UrlOpener>>,
    gap: DefaultDirectRateLimiter,
    lane: Lane,
    limit: Duration,
    warnings: WarnBudget,
}

impl GithubHandler {
    pub fn new(github: Arc<Github>, opener: Option<Arc<dyn UrlOpener>>) -> Self {
        Self {
            github,
            opener,
            gap: DefaultDirectRateLimiter::direct(
                Quota::with_period(bureau_core::actions::SHORTCUT_GAP).unwrap(),
            ),
            lane: Lane::default(),
            limit: ACTION_TIMEOUT,
            warnings: WarnBudget::default(),
        }
    }

    async fn run(&self, id: &str) -> Result<(), ActionError> {
        let Some(pr) = id.strip_prefix("pr:") else {
            self.warnings
                .warn(format_args!("unknown github action {}", printable(id, 32)));
            return Err(ActionError::new("unknown id"));
        };
        let url = self.github.pr_url(pr).ok_or_else(|| {
            self.warnings.warn(format_args!(
                "board asked for unknown pull request {}",
                printable(pr, 32)
            ));
            ActionError::new("unknown id")
        })?;
        if !url.starts_with("https://github.com/") || crate::shortcut::check_url(&url).is_err() {
            return Err(ActionError::new("failed"));
        }
        // PROTOCOL.md: "not supported" when it can't open a page (before any allowance is spent).
        let opener = self
            .opener
            .clone()
            .ok_or(ActionError::new("not supported"))?;
        if self.gap.check().is_err() {
            return Err(ActionError::new("too soon"));
        }
        let permit = self.lane.enter(&self.warnings)?;
        permit.run(self.limit, move || opener.open_url(&url)).await
    }
}

impl ActionHandler for GithubHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Github
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(self.run(id))
    }
}

/// The one decision `report` and `open` share: the report, and the settings when it is on.
fn plan(cfg: &Config, outside: &Outside) -> (Report, Option<GithubConfig>) {
    let mut notes = Vec::new();
    let Some(section) = cfg.github(&mut notes) else {
        let off = if notes.is_empty() {
            Report::not_configured(NAME, "not configured ([github] in config.toml)")
        } else {
            Report::unavailable(NAME, "off: a bad value in its settings (see the warning)")
        };
        return (off.with_warnings(notes), None);
    };
    let config =
        GithubConfig::from_section(section, (outside.secret)(secrets::GITHUB.name), &mut notes);
    if config.token.is_empty() {
        let off = Report::unavailable(NAME, format!("no {} saved", secrets::GITHUB.label));
        return (off.with_warnings(notes), None);
    }
    let n = config.repos.len();
    let line = format!(
        "{n} repositor{}{}",
        if n == 1 { "y" } else { "ies" },
        if config.show_contributions {
            ", and the year's contributions"
        } else {
            ""
        }
    );
    (
        Report::on(NAME, vec![line]).with_warnings(notes),
        Some(config),
    )
}

#[cfg(test)]
mod tests {
    use super::super::testing::{act, caps, outside, silent};
    use super::super::{Internet, Os};
    use super::*;
    use bureau_core::config::parse;
    use bureau_core::secrets::Token;
    use std::cell::Cell;
    use std::path::Path;
    use std::sync::Mutex;

    /// (whether there is one, whether the token was looked up, whether the door was made).
    fn open(text: &str, token: &str) -> (Option<GithubIntegration>, bool, bool) {
        let cfg = parse(text).unwrap();
        let (asked, built) = (Cell::new(false), Cell::new(false));
        let secret = |name: &str| {
            assert_eq!(name, "github");
            asked.set(true);
            Token::new(token)
        };
        let internet = Internet::offline().with_web(|service| {
            assert_eq!(service, Service::Github, "GitHub's door is GitHub's");
            built.set(true);
            silent()
        });
        let (report, got) =
            GithubIntegration::open(&cfg, &outside(Path::new("."), &secret, internet));
        assert_eq!(report.is_on(), got.is_some(), "{report:?}");
        (got, asked.get(), built.get())
    }

    #[test]
    fn github_needs_its_section_and_a_token() {
        let (none, asked, built) = open("[[shortcuts]]\nid=\"a\"\nkind=\"lock\"\n", "t");
        assert!(
            none.is_none() && !asked && !built,
            "no section: nothing is looked up"
        );
        let (none, asked, built) = open("[github]\nrepos = [\"a/b\"]\n", "");
        assert!(
            none.is_none() && asked && !built,
            "no token: no client is made"
        );
        let (some, _, built) = open("[github]\n", "t");
        let some = some.expect("a token alone is enough (no repos needed)");
        assert!(built);
        assert_eq!(caps(&some), ["github"]);
        assert_eq!(some.handler().unwrap().kind(), ActionKind::Github);
        let cfg = parse("[github]\n").unwrap();
        let (report, no_client) = GithubIntegration::open(
            &cfg,
            &outside(Path::new("."), &|_| Token::new("t"), Internet::offline()),
        );
        assert!(no_client.is_none(), "no HTTPS client: no GitHub, no crash");
        assert_eq!(report, Report::unavailable("GitHub", "offline"));
    }

    #[test]
    fn the_report_says_what_it_reads_or_why_it_is_off() {
        let report = |text: &str, token: &str| {
            let secret = |_: &str| Token::new(token);
            GithubIntegration::report(
                &parse(text).unwrap(),
                &outside(Path::new("."), &secret, Internet::offline()),
            )
        };
        assert_eq!(
            report("", "SENTINEL"),
            Report::not_configured("GitHub", "not configured ([github] in config.toml)")
        );
        let none = report("[github]\n", "");
        assert_eq!(none.state, super::super::State::Unavailable);
        assert_eq!(none.lines, ["no GitHub token saved"]);
        assert_eq!(none.warnings.len(), 1, "the reader's note: {none:?}");
        let on = report("[github]\nrepos = [\"a/b\", \"c/d\"]\n", "SENTINEL");
        assert!(on.is_on());
        assert_eq!(on.lines, ["2 repositories, and the year's contributions"]);
        assert!(!format!("{on:?}").contains("SENTINEL"));
        let left_out = report("[github]\nrepos = [\"x\"]\n", "t");
        assert_eq!(
            left_out.lines,
            ["0 repositories, and the year's contributions"]
        );
        assert_eq!(left_out.warnings.len(), 1, "{left_out:?}");
    }

    #[derive(Default)]
    struct Browser {
        opened: Mutex<Vec<String>>,
    }
    impl UrlOpener for Browser {
        fn open_url(&self, url: &str) -> Result<(), ActionError> {
            self.opened.lock().unwrap().push(url.to_string());
            Ok(())
        }
    }

    /// A source whose last message listed `r0:41` (octo/demo#41).
    fn source() -> Arc<Github> {
        let (web, clock) = silent().unwrap();
        let config = GithubConfig::from_section(
            bureau_core::config::github::GithubSection::default(),
            Token::new("t"),
            &mut Vec::new(),
        );
        let github = Arc::new(Github::new(config, web, clock));
        github.list_pr_for_test("r0:41", "octo/demo", 41);
        github
    }

    #[tokio::test]
    async fn open_pr_works_with_github_configured_and_no_shortcut_runner() {
        let browser = Arc::new(Browser::default());
        // The OS has a URL opener and no shortcut runner at all.
        let cfg = parse("[github]\n").unwrap();
        let os = Os {
            urls: Some(browser.clone()),
            ..Os::none()
        };
        assert!(os.shortcuts.is_none());
        let outside = Outside {
            os,
            ..outside(
                Path::new("."),
                &|_| Token::new("t"),
                Internet::offline().with_web(|_| silent()),
            )
        };
        let integration = GithubIntegration::open(&cfg, &outside).1.unwrap();
        integration
            .github
            .list_pr_for_test("r0:41", "octo/demo", 41);
        let handler = integration.handler().unwrap();
        assert_eq!(act(&*handler, "pr:r0:41").await, Ok(()));
        assert_eq!(
            *browser.opened.lock().unwrap(),
            ["https://github.com/octo/demo/pull/41"]
        );
    }

    #[tokio::test]
    async fn only_a_listed_pull_request_is_opened_and_once_a_second() {
        let browser = Arc::new(Browser::default());
        let h = GithubHandler::new(source(), Some(browser.clone()));
        for bad in ["pr:r0:42", "pr:", "r0:41", "pr:https://evil.example/", ""] {
            assert_eq!(
                act(&h, bad).await,
                Err(ActionError::new("unknown id")),
                "{bad:?}"
            );
        }
        assert_eq!(act(&h, "pr:r0:41").await, Ok(()));
        assert_eq!(act(&h, "pr:r0:41").await, Err(ActionError::new("too soon")));
        assert_eq!(browser.opened.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn without_a_url_opener_open_is_not_supported() {
        let h = GithubHandler::new(source(), None);
        assert_eq!(
            act(&h, "pr:r0:42").await,
            Err(ActionError::new("unknown id"))
        );
        assert_eq!(
            act(&h, "pr:r0:41").await,
            Err(ActionError::new("not supported"))
        );
    }
}
