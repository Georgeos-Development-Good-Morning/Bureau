//! Integrations (GLOSSARY.md): one module per kind of thing the companion does for the board —
//! stats, media (with lyrics), lights, Claude, transit, GitHub, countdowns, uptime, internet,
//! shortcuts, monitor.
//!
//! Each has the same small interface. `open` is given the typed config (the section readers of
//! `bureau_core::config`) and what it needs from outside (`Outside`: the config folder, secrets
//! by name, the internet doors, the OS's providers) and returns its `Report` — on, or absent
//! with the reason (not configured, or not available on this computer), and the lines saying
//! what it does — with, when it is on, a live integration (`Integration`) offering its feeds,
//! what it adds to `hello` beyond them, and, if it takes actions, the handler for its
//! `ActionKind` with its own throttle. Each `open` starts with its kind's `report`, which reads
//! and decides but builds and starts nothing, so `bureau doctor` prints the companion's own
//! decisions without waking a light or reading the Claude spool away. The assembly
//! (bureau-runtime) is a list of these; the router (`crate::dispatch`) sends each action to the
//! handler of its kind.
//!
//! Everything an integration builds once (sources with their caches and backoff, a handler's
//! rate limits and stuck-worker lanes, a feed's refresher) lives as long as it does, so a board
//! that reconnects gets no fresh allowances and no fresh request budget.
//!
//! The security rule holds in every handler: the board only names things; each handler looks the
//! name up in the companion's own config or state, refuses one it doesn't know, and never runs,
//! opens or writes anything the board sent.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bureau_core::claude_tracker::{Focus, NoFocus};
use bureau_core::feed::{FeedSpec, Refresher};
use bureau_core::protocol::Message;
use bureau_core::secrets::Token;

use crate::dispatch::ActionHandler;
use crate::display::Display;
use crate::internet::Reach;
use crate::media::MediaProvider;
use crate::mic::Microphones;
use crate::net::ByteCounters;
use crate::shortcut::{ShortcutRunner, UrlOpener};
use crate::uptime::Probe;
use crate::web::{Clock, Service, WebGet};

pub mod claude;
pub mod countdowns;
pub mod display;
pub mod github;
pub mod internet;
pub mod lights;
pub mod media;
pub mod shortcuts;
pub mod stats;
pub mod transit;
pub mod uptime;

/// A live integration: what it gives each session, and the handler that outlives them.
pub trait Integration: Send + Sync {
    /// Its feeds, each with the refresher its handler uses to make it send now. Called once per
    /// session; the specs capture the integration's long-lived sources.
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        Vec::new()
    }

    /// What it adds to `hello` beyond what its feeds announce (`shortcuts`: a runner, no feed).
    fn capabilities(&self) -> Vec<&'static str> {
        Vec::new()
    }

    /// The handler for its kind of action, if it takes actions: the same one for every session.
    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        None
    }

    /// A message the board gets before any feed's (the shortcuts' `config`).
    fn config(&self) -> Option<Message> {
        None
    }

    /// What it keeps doing for the companion's whole life, whether or not a board is signed in
    /// (the agent events are read, so a question asked while the board was away is known when it
    /// is back). Called once, when the Runtime starts.
    fn upkeep(&self) -> Option<Upkeep> {
        None
    }
}

/// A job the Runtime runs on a blocking thread every `every` until it stops.
pub struct Upkeep {
    pub every: Duration,
    pub work: Arc<dyn Fn() + Send + Sync>,
}

/// A web door for one service and the clock its source runs on, or why there is none.
pub type Plumbing = Result<(Arc<dyn WebGet>, Arc<dyn Clock>), String>;

/// The internet doors an integration may ask for, made only when one is wanted (a computer with
/// no Transit settings never builds an HTTPS client). The real ones are bureau-runtime's
/// (`web_http`, `calendar_http`, `uptime_http`, `reach_tcp`); `offline()` refuses them all.
pub struct Internet<'a> {
    web: Box<dyn Fn(Service) -> Plumbing + 'a>,
    calendars: Box<dyn Fn() -> Plumbing + 'a>,
    probe: Box<dyn Fn() -> Result<Arc<dyn Probe>, String> + 'a>,
    reach: Box<dyn Fn() -> Result<Arc<dyn Reach>, String> + 'a>,
}

impl<'a> Internet<'a> {
    /// No door at all.
    pub fn offline() -> Self {
        Self {
            web: Box::new(|_| Err("offline".into())),
            calendars: Box::new(|| Err("offline".into())),
            probe: Box::new(|| Err("offline".into())),
            reach: Box::new(|| Err("offline".into())),
        }
    }

    /// The door to one service (its host alone, its own credential header).
    pub fn with_web(mut self, web: impl Fn(Service) -> Plumbing + 'a) -> Self {
        self.web = Box::new(web);
        self
    }

    /// The door for calendar feeds (any https address, no credential).
    pub fn with_calendars(mut self, calendars: impl Fn() -> Plumbing + 'a) -> Self {
        self.calendars = Box::new(calendars);
        self
    }

    /// What checks the websites of `[[sites]]`.
    pub fn with_probe(mut self, probe: impl Fn() -> Result<Arc<dyn Probe>, String> + 'a) -> Self {
        self.probe = Box::new(probe);
        self
    }

    /// What opens the Internet view's sample connections.
    pub fn with_reach(mut self, reach: impl Fn() -> Result<Arc<dyn Reach>, String> + 'a) -> Self {
        self.reach = Box::new(reach);
        self
    }

    pub fn web(&self, service: Service) -> Plumbing {
        (self.web)(service)
    }

    pub fn calendars(&self) -> Plumbing {
        (self.calendars)()
    }

    pub fn probe(&self) -> Result<Arc<dyn Probe>, String> {
        (self.probe)()
    }

    pub fn reach(&self) -> Result<Arc<dyn Reach>, String> {
        (self.reach)()
    }
}

/// This OS's providers (GLOSSARY.md), each None where the OS has none yet.
pub struct Os {
    pub media: Option<Arc<dyn MediaProvider>>,
    pub shortcuts: Option<Arc<dyn ShortcutRunner>>,
    /// What opens a web page in the person's browser (a pull request).
    pub urls: Option<Arc<dyn UrlOpener>>,
    /// What finds and raises an agent session's terminal window.
    pub focus: Arc<dyn Focus>,
    /// What says whether the monitor is on.
    pub display: Option<Arc<dyn Display>>,
    /// What reads the network cards' byte counters.
    pub counters: Option<Arc<dyn ByteCounters>>,
    /// What reads and sets the default microphones.
    pub mics: Option<Arc<dyn Microphones>>,
}

impl Os {
    /// No provider at all.
    pub fn none() -> Self {
        Self {
            media: None,
            shortcuts: None,
            urls: None,
            focus: Arc::new(NoFocus),
            display: None,
            counters: None,
            mics: None,
        }
    }

    /// This OS's own.
    pub fn system() -> Self {
        Self {
            media: crate::system_media(),
            shortcuts: crate::system_shortcuts(),
            urls: crate::system_url_opener(),
            focus: crate::focus::system_focus(),
            display: crate::system_display(),
            counters: crate::system_counters(),
            mics: crate::system_mics(),
        }
    }
}

/// What an integration may need from outside config.toml.
pub struct Outside<'a> {
    /// The config folder (caches, the Claude spool, config.toml for the lights' hide/show).
    pub dir: &'a Path,
    /// A secret by its name (`bureau_core::secrets`): looked up only by an integration whose
    /// section is in config.toml, and sent nowhere but its own service's door.
    pub secret: &'a dyn Fn(&str) -> Token,
    pub internet: Internet<'a>,
    pub os: Os,
}

/// Whether an integration runs, as its report says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    On,
    /// config.toml doesn't ask for it.
    NotConfigured,
    /// Asked for, but this computer can't run it: no provider on this OS, a key not saved,
    /// nothing usable in its settings, no internet door.
    Unavailable,
}

/// What opening an integration decided, in words a person reads (`bureau doctor`, the log, the
/// tray app's `Running::integrations`): whether it runs and why not, what it does (each light
/// and how it is reached), and what a bad value in its section turned off or left out. Never a
/// secret's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The integration's name as a person reads it ("Lights").
    pub name: &'static str,
    pub state: State,
    /// What it does, or why it is absent; one line each.
    pub lines: Vec<String>,
    /// What its section readers left out or turned off (logged by `open`).
    pub warnings: Vec<String>,
}

impl Report {
    pub fn on(name: &'static str, lines: Vec<String>) -> Self {
        Self::new(name, State::On, lines)
    }

    pub fn not_configured(name: &'static str, why: impl Into<String>) -> Self {
        Self::new(name, State::NotConfigured, vec![why.into()])
    }

    pub fn unavailable(name: &'static str, why: impl Into<String>) -> Self {
        Self::new(name, State::Unavailable, vec![why.into()])
    }

    pub fn new(name: &'static str, state: State, lines: Vec<String>) -> Self {
        Self {
            name,
            state,
            lines,
            warnings: Vec::new(),
        }
    }

    pub fn with_warnings(mut self, warnings: Vec<String>) -> Self {
        self.warnings = warnings;
        self
    }

    pub fn is_on(&self) -> bool {
        self.state == State::On
    }

    /// Unavailable after all, for `why` (logged): `open`'s word when building failed after the
    /// report said on (an internet door that couldn't be made, a source with nothing to show).
    fn failed(mut self, why: impl Into<String>) -> Self {
        let why = why.into();
        tracing::warn!("{} is off: {why}", self.name);
        self.state = State::Unavailable;
        self.lines = vec![why];
        self
    }

    /// The warnings, in the log: `open` says them at start-up, `bureau doctor` prints them.
    fn log_warnings(&self) {
        for note in &self.warnings {
            tracing::warn!("{note}");
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! What the integrations' tests share.

    use super::*;
    use crate::web::{SystemClock, WebError};

    /// A web that answers nothing.
    pub struct Silent;

    impl WebGet for Silent {
        fn get(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _max_bytes: usize,
            _timeout: std::time::Duration,
        ) -> Result<Vec<u8>, WebError> {
            Err(WebError::Failed("silent".into()))
        }
    }

    pub fn silent() -> Plumbing {
        Ok((
            Arc::new(Silent) as Arc<dyn WebGet>,
            Arc::new(SystemClock::new()) as Arc<dyn Clock>,
        ))
    }

    /// Every secret set to "k".
    pub fn every_key(_: &str) -> Token {
        Token::new("k")
    }

    /// No secret set.
    pub fn no_key(_: &str) -> Token {
        Token::new("")
    }

    pub fn outside<'a>(
        dir: &'a Path,
        secret: &'a dyn Fn(&str) -> Token,
        internet: Internet<'a>,
    ) -> Outside<'a> {
        Outside {
            dir,
            secret,
            internet,
            os: Os::none(),
        }
    }

    /// What one integration says in `hello`.
    pub fn caps(i: &dyn Integration) -> Vec<&'static str> {
        let feeds = bureau_core::feed::FeedSet::with_refreshers(i.feeds());
        let mut caps = feeds.capabilities();
        caps.extend(i.capabilities());
        caps
    }

    /// An action's answer through the handler alone.
    pub async fn act(
        h: &dyn ActionHandler,
        id: &str,
    ) -> Result<(), bureau_core::actions::ActionError> {
        h.act(id).await
    }
}
