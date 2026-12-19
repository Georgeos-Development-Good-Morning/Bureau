//! What a session is made of: a list of integrations (`bureau_providers::integration`), each
//! made once from config.toml and what it needs from outside, and the router their action
//! handlers are registered in. Opening each also gives its report (GLOSSARY.md "Integration
//! report"); the assembly keeps them all, absent ones too, in `hello`'s order (`reports`), and
//! `reports()` gives the same list without opening anything, for `bureau doctor`.
//!
//! Everything here outlives a session: the integrations' sources and handlers (a board that
//! reconnects gets no fresh allowances), the log budgets, the `diag` writer. Each session gets a
//! fresh `FeedSet` over them.

use std::path::Path;
use std::sync::Arc;

use bureau_core::board_info::DiagWriter;
use bureau_core::config::Config;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, Turns};
use bureau_core::session::Extras;
use bureau_core::throttle::WarnBudget;
use bureau_providers::StatsFeed;
use bureau_providers::dispatch::Router;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::integration::claude::ClaudeIntegration;
use bureau_providers::integration::countdowns::CountdownsIntegration;
use bureau_providers::integration::display::DisplayIntegration;
use bureau_providers::integration::github::GithubIntegration;
use bureau_providers::integration::internet::InternetIntegration;
use bureau_providers::integration::lights::LightsIntegration;
use bureau_providers::integration::media::MediaIntegration;
use bureau_providers::integration::shortcuts::ShortcutsIntegration;
use bureau_providers::integration::stats::StatsIntegration;
use bureau_providers::integration::transit::TransitIntegration;
use bureau_providers::integration::uptime::UptimeIntegration;
use bureau_providers::integration::{Integration, Internet, Os, Outside, Report, Upkeep};
use bureau_providers::internet::Reach;
use bureau_providers::lights::Lights;
use bureau_providers::uptime::Probe;
use bureau_providers::web::{Clock, SystemClock, WebGet};

pub struct Parts {
    pub feeds: FeedSet,
    pub extras: Extras,
    /// Capabilities that no feed gives (`shortcuts`: the runner, not a feed).
    pub extra_caps: Vec<&'static str>,
}

pub struct Assembly {
    /// The OS's counters, opened by the caller (and again, when that failed): not from config.
    stats: Option<StatsFeed>,
    /// Every other integration this computer has, in the order `hello` lists them.
    integrations: Vec<Box<dyn Integration>>,
    /// What opening each said, in the same order, the absent ones too.
    reports: Vec<Report>,
    /// The lights, when there are any (the Status page asks them their states).
    lights: Option<Arc<Lights>>,
    /// The covers' signal strength, which the board's `diag` sets.
    signal: CoverSignal,
    /// Each integration's action handler by its kind; made once, like the handlers.
    router: Arc<Router>,
    /// Log budgets for what the board can provoke: made once, like the router, so a new session
    /// does not start with a full allowance. One for the handler, one for the session.
    handler_warnings: Arc<WarnBudget>,
    bad_messages: Arc<WarnBudget>,
    /// Keeps the board's last `diag` in `board-diag.json` (`bureau board-info` reads it). One for
    /// the life of the program, so its "not again within 30 s" memory spans reconnects.
    diag: Arc<DiagWriter>,
    /// The feeds' turns: a read that hangs in one session is waited for in the next.
    turns: Turns,
}

impl Assembly {
    /// `dir` is the config folder. Secrets come from the system's (environment, keychain), the
    /// internet doors are this crate's adapters, the providers this OS's.
    pub fn new(stats: Option<StatsFeed>, cfg: &Config, dir: &Path) -> Self {
        let secrets = bureau_core::secrets::system();
        let secret = |name: &str| secrets.value_of(name);
        let clock = || Arc::new(SystemClock::new()) as Arc<dyn Clock>;
        let internet = Internet::offline()
            .with_web(|service| {
                let web: Arc<dyn WebGet> = Arc::new(crate::web_http::HttpWeb::new(service)?);
                Ok((web, clock()))
            })
            .with_calendars(|| {
                let web: Arc<dyn WebGet> = Arc::new(crate::calendar_http::HttpCalendar::new()?);
                Ok((web, clock()))
            })
            .with_probe(|| Ok(Arc::new(crate::uptime_http::HttpProbe::new()?) as Arc<dyn Probe>))
            .with_reach(|| Ok(Arc::new(crate::reach_tcp::TcpReach) as Arc<dyn Reach>));
        let outside = Outside {
            dir,
            secret: &secret,
            internet,
            os: Os::system(),
        };
        Self::with(stats, cfg, &outside)
    }

    /// The integrations `cfg` and `outside` make, in `hello`'s order. Only the lights are handed
    /// to another (Claude's alerts flash them).
    pub fn with(stats: Option<StatsFeed>, cfg: &Config, outside: &Outside) -> Self {
        let dir = outside.dir;
        let signal = CoverSignal::from_saved(
            bureau_core::board_info::read(&bureau_core::board_info::diag_path(dir)).as_ref(),
            bureau_core::board_info::unix_now(),
        );
        let lights = LightsIntegration::open(cfg, outside);
        let lights_of = lights.1.as_ref().map(LightsIntegration::lights);
        let opened = [
            boxed(MediaIntegration::open(cfg, outside, signal.clone())),
            boxed(lights),
            boxed(ClaudeIntegration::open(cfg, outside, lights_of.clone())),
            boxed(TransitIntegration::open(cfg, outside)),
            boxed(GithubIntegration::open(cfg, outside)),
            boxed(CountdownsIntegration::open(cfg, outside)),
            boxed(UptimeIntegration::open(cfg, outside)),
            boxed(InternetIntegration::open(cfg, outside)),
            boxed(ShortcutsIntegration::open(cfg, outside)),
            boxed(DisplayIntegration::open(cfg, outside)),
        ];
        let (reports, integrations): (Vec<Report>, Vec<_>) = opened.into_iter().unzip();
        let integrations: Vec<Box<dyn Integration>> = integrations.into_iter().flatten().collect();
        let router = Router::new(integrations.iter().filter_map(|i| i.handler()).collect());
        Self {
            stats,
            integrations,
            reports,
            lights: lights_of,
            signal,
            router: Arc::new(router),
            handler_warnings: Arc::default(),
            bad_messages: Arc::default(),
            diag: Arc::new(DiagWriter::new(dir)),
            turns: Turns::default(),
        }
    }

    /// What opening each integration said, in `hello`'s order: on, or why absent, and what it
    /// does (stats, opened by the caller, is not among them).
    pub fn reports(&self) -> &[Report] {
        &self.reports
    }

    /// The lights of config.toml, when there are any (the Status page asks them their states).
    pub fn lights(&self) -> Option<Arc<Lights>> {
        self.lights.clone()
    }

    pub fn has_stats(&self) -> bool {
        self.stats.is_some()
    }

    /// Before `hello`: gives a stats source still opening in the background up to `limit` to
    /// finish, so that its capability is in this session's `hello`.
    pub async fn settle_stats(&self, limit: std::time::Duration) {
        if let Some(stats) = self.stats.clone() {
            // A blocking wait on a thread of the blocking pool; a failed join changes nothing.
            let _ = tokio::task::spawn_blocking(move || stats.settle(limit)).await;
        }
    }

    pub fn set_stats(&mut self, stats: Option<StatsFeed>) {
        self.stats = stats;
    }

    /// What the integrations keep doing for the companion's whole life.
    pub fn upkeep(&self) -> Vec<Upkeep> {
        self.integrations
            .iter()
            .filter_map(|i| i.upkeep())
            .collect()
    }

    /// Feeds and handler for one session.
    pub fn parts(&self) -> Parts {
        let stats = self.stats.clone().map(StatsIntegration::new);
        let list: Vec<&dyn Integration> = stats
            .iter()
            .map(|s| s as &dyn Integration)
            .chain(self.integrations.iter().map(|i| i.as_ref()))
            .collect();
        let feeds = FeedSet::with_refreshers(list.iter().flat_map(|i| i.feeds()).collect())
            .taking_turns(self.turns.clone());
        let extra_caps = list.iter().flat_map(|i| i.capabilities()).collect();
        let config = list.iter().find_map(|i| i.config());
        let diag = self.diag.clone();
        let handler = CompanionHandler::new(self.signal.clone())
            .with_warnings(self.handler_warnings.clone())
            .with_diag_sink(Arc::new(move |clean| diag.record(clean)))
            .with_router(self.router.clone());
        Parts {
            feeds,
            extras: Extras::new(config, Arc::new(handler))
                .with_bad_messages(self.bad_messages.clone()),
            extra_caps,
        }
    }
}

fn boxed<I: Integration + 'static>(
    (report, i): (Report, Option<I>),
) -> (Report, Option<Box<dyn Integration>>) {
    (report, i.map(|i| Box::new(i) as Box<dyn Integration>))
}

/// What each integration `cfg` and `outside` make would say, in `hello`'s order, and the same
/// list as `Assembly::with` (its test holds them together): their `report`s, which build and start
/// nothing (`bureau doctor`).
pub fn reports(cfg: &Config, outside: &Outside) -> Vec<Report> {
    vec![
        MediaIntegration::report(cfg, outside),
        LightsIntegration::report(cfg, outside),
        ClaudeIntegration::report(cfg, outside),
        TransitIntegration::report(cfg, outside),
        GithubIntegration::report(cfg, outside),
        CountdownsIntegration::report(cfg, outside),
        UptimeIntegration::report(cfg, outside),
        InternetIntegration::report(cfg, outside),
        ShortcutsIntegration::report(cfg, outside),
        DisplayIntegration::report(cfg, outside),
    ]
}

/// `reports` on this computer: the system's secrets (whether each is saved) and this OS's
/// providers; no internet door is made. `dir` is the config folder.
pub fn system_reports(cfg: &Config, dir: &Path) -> Vec<Report> {
    let secrets = bureau_core::secrets::system();
    let secret = |name: &str| secrets.value_of(name);
    let outside = Outside {
        dir,
        secret: &secret,
        internet: Internet::offline(),
        os: Os::system(),
    };
    reports(cfg, &outside)
}

#[cfg(test)]
mod tests;
