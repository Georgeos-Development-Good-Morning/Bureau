//! What a session is made of: the feeds, and what to do with what the board sends.
//!
//! The OS's stats sources (opened once by the caller, shared), the media provider and the
//! album-cover signal outlive any one session; each session gets feeds built over them.

use std::path::Path;
use std::sync::Arc;

use bureau_core::board_info::DiagWriter;
use bureau_core::claude_tracker::{AlertSink, Claude, ClaudeConfig, ClaudeFeed, Focus};
use bureau_core::config::Config;
use bureau_core::config::transit::TransitSource;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::secrets::{self, Token};
use bureau_core::session::Extras;
use bureau_core::shortcuts::{Shortcut, config_message, shortcuts};
use bureau_core::throttle::WarnBudget;
use bureau_providers::countdowns::{CountdownConfig, Countdowns, CountdownsFeed};
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::flash::FlashLights;
use bureau_providers::focus::system_focus;
use bureau_providers::github::{Github, GithubConfig, GithubFeed};
use bureau_providers::govee_cloud::{GoveeCloud, SceneCloud};
use bureau_providers::handler::CompanionHandler;
use bureau_providers::lights::{Lights, LightsFeed};
use bureau_providers::lyrics::{Lrclib, Lyrics, LyricsConfig, LyricsFeed};
use bureau_providers::shortcut::ShortcutRunner;
use bureau_providers::stm::{StmConfig, StmTransit};
use bureau_providers::transit::{TransitApp, TransitAppConfig, TransitFeed, TransitRead};
use bureau_providers::uptime::{Probe, Uptime, UptimeFeed};
use bureau_providers::web::{Clock, Service, SystemClock, WebGet};
use bureau_providers::{
    MediaFeed, MediaProvider, MediaSent, MediaState, StatsFeed, system_media, system_shortcuts,
};

pub struct Parts {
    pub feeds: FeedSet,
    pub extras: Extras,
    /// Capabilities that no feed gives (`shortcuts`: the runner, not a feed).
    pub extra_caps: Vec<&'static str>,
}

pub struct Assembly {
    stats: Option<StatsFeed>,
    media: Option<Arc<dyn MediaProvider>>,
    signal: CoverSignal,
    state: MediaState,
    /// The `[[shortcuts]]` of config.toml: the only things the board can ask to start.
    shortcuts: Vec<Shortcut>,
    runner: Option<Arc<dyn ShortcutRunner>>,
    /// The `[[lights]]` of config.toml that this build can reach; None when there are none, so
    /// no `lights` capability is advertised. Built once: its sockets and what it has heard from
    /// the lights outlive a session.
    lights: Option<Arc<Lights>>,
    /// The Claude tracker (`[claude] enabled = true`): its sessions are kept across sessions of
    /// the board, and "Show on PC" looks them up here. None: no `claude` capability.
    claude: Option<Arc<Claude>>,
    /// The `flash_lights` that turn a colour when a session needs you.
    flash: Option<Arc<FlashLights>>,
    /// The Transit tab's source (the Transit app's API, else STM's), None when neither has a key
    /// and stops: no `transit` capability. Built once: its call budget, backoff and last reading
    /// outlive a session.
    transit: Option<Arc<dyn TransitRead>>,
    /// The GitHub tab's source (`[github]` with a token), None otherwise: no `github` capability.
    /// Built once: its held values, ETags and rate-limit state outlive a session.
    github: Option<Arc<Github>>,
    /// The Agenda tab's website checks (`[[sites]]`), None when there are none: no `uptime`
    /// capability.
    uptime: Option<Arc<Uptime>>,
    /// Synced lyrics (`[media] lyrics = true`), None otherwise: no `media.lyrics` capability and
    /// no request to LRCLIB. Built once: its cache and backoff outlive a session.
    lyrics: Option<Arc<Lyrics>>,
    /// What the media feed has sent the board, for the lyrics feed (kept across sessions, like
    /// `state`; the media feed clears it when a session begins).
    media_sent: MediaSent,
    /// The Agenda tab's countdowns (`[countdowns]`), None when there is nothing to count down to:
    /// no `countdowns` capability. Built once: the calendars' last copies and their retry timers
    /// outlive a session.
    countdowns: Option<Arc<Countdowns>>,
    /// Built once: its rate limiter and stuck-worker gates must outlive a session, or a board
    /// that reconnects after each burst would get fresh allowances. Only the media refresher
    /// (tied to a session's feeds) is swapped in by `parts`.
    dispatcher: Option<Arc<Dispatcher>>,
    /// Log budgets for what the board can provoke: made once, like the dispatcher, so a new
    /// session does not start with a full allowance. One for the handler, one for the session.
    handler_warnings: Arc<WarnBudget>,
    bad_messages: Arc<WarnBudget>,
    /// Keeps the board's last `diag` in `board-diag.json` (`bureau board-info` reads it). One for
    /// the life of the program, so its "not again within 30 s" memory spans reconnects.
    diag: Arc<DiagWriter>,
}

impl Assembly {
    /// `dir` is the config folder (`board-diag.json` goes there).
    pub fn new(stats: Option<StatsFeed>, cfg: &Config, dir: &Path) -> Self {
        let plumbing = |service| {
            let web: Arc<dyn WebGet> = Arc::new(crate::web_http::HttpWeb::new(service)?);
            Ok((web, Arc::new(SystemClock::new()) as Arc<dyn Clock>))
        };
        let secrets = bureau_core::secrets::system();
        let key = |name: &str| secrets.value_of(name);
        let transit = transit_source(cfg, dir, &key, &plumbing);
        let github = github_source(cfg, &key, &plumbing);
        let uptime = uptime_source(cfg, &|| {
            Ok(Arc::new(crate::uptime_http::HttpProbe::new()?) as Arc<dyn Probe>)
        });
        let govee_cloud = govee_cloud_source(cfg, &key, &plumbing);
        // A tap on a pull request is looked up in the GitHub source's own table.
        let mut assembly = Self::build(
            stats,
            cfg,
            dir,
            system_media(),
            system_shortcuts(),
            system_focus(),
            transit,
            github,
            govee_cloud,
        );
        assembly.uptime = uptime;
        assembly.lyrics = lyrics_source(cfg, dir, &plumbing);
        assembly.countdowns = countdowns_source(cfg, &|| {
            Ok((
                Arc::new(crate::calendar_http::HttpCalendar::new()?) as Arc<dyn WebGet>,
                Arc::new(SystemClock::new()) as Arc<dyn Clock>,
            ))
        });
        assembly
    }

    /// `build` with no Govee cloud: the lights have no scenes.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn with_parts(
        stats: Option<StatsFeed>,
        cfg: &Config,
        dir: &Path,
        media: Option<Arc<dyn MediaProvider>>,
        runner: Option<Arc<dyn ShortcutRunner>>,
        focus: Arc<dyn Focus>,
        transit: Option<Arc<dyn TransitRead>>,
        github: Option<Arc<Github>>,
    ) -> Self {
        Self::build(stats, cfg, dir, media, runner, focus, transit, github, None)
    }

    #[allow(clippy::too_many_arguments)] // every source is one argument, so tests can leave any out
    fn build(
        stats: Option<StatsFeed>,
        cfg: &Config,
        dir: &Path,
        media: Option<Arc<dyn MediaProvider>>,
        runner: Option<Arc<dyn ShortcutRunner>>,
        focus: Arc<dyn Focus>,
        transit: Option<Arc<dyn TransitRead>>,
        github: Option<Arc<Github>>,
        govee_cloud: Option<Arc<dyn SceneCloud>>,
    ) -> Self {
        let state = MediaState::default();
        let shortcuts = shortcuts(cfg);
        let (configs, skipped) = bureau_core::lights::lights(&cfg.rest);
        for why in skipped {
            tracing::warn!("{why}");
        }
        // Groups, order and hiding; config::parse already refused a bad layout, so the default
        // here (no groups) is only for a Config built some other way.
        let layout = bureau_core::light_layout::of_rest(&cfg.rest)
            .map_err(|why| tracing::warn!("{why}"))
            .ok();
        let lights = Some(Arc::new(Lights::system_with_layout(
            configs,
            layout,
            bureau_core::light_layout::config_path(dir),
            govee_cloud,
        )))
        .filter(|l| !l.is_empty());
        let claude_cfg = ClaudeConfig::from_config(&cfg.rest, dir);
        let flash = FlashLights::new(
            lights.clone(),
            claude_cfg.flash_lights.clone(),
            claude_cfg.usage_alert_pct,
        );
        let claude = claude_cfg.enabled.then(|| {
            let claude = Arc::new(Claude::new(claude_cfg, focus));
            claude.start(); // the hooks start writing from now on
            claude
        });
        let dispatcher = match (&runner, &lights, &claude) {
            (None, None, None) => None,
            (runner, lights, claude) => {
                let mut d = match runner {
                    Some(runner) => Dispatcher::new(
                        shortcuts.clone(),
                        runner.clone(),
                        media.clone(),
                        state.clone(),
                        None,
                    ),
                    None => Dispatcher::without_shortcuts(),
                };
                if let Some(l) = lights {
                    d = d.with_lights(l.clone());
                }
                if let Some(c) = claude {
                    d = d.with_claude(c.clone());
                }
                if let Some(g) = &github {
                    d = d.with_github(g.clone());
                }
                Some(d)
            }
        }
        .map(Arc::new);
        Self {
            stats,
            media,
            signal: CoverSignal::from_saved(
                bureau_core::board_info::read(&bureau_core::board_info::diag_path(dir)).as_ref(),
                bureau_core::board_info::unix_now(),
            ),
            state,
            shortcuts,
            runner,
            lights,
            claude,
            flash,
            transit,
            github,
            uptime: None,
            lyrics: None,
            media_sent: MediaSent::default(),
            countdowns: None,
            dispatcher,
            handler_warnings: Arc::default(),
            bad_messages: Arc::default(),
            diag: Arc::new(DiagWriter::new(dir)),
        }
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

    /// Feeds and handler for one session.
    pub fn parts(&self) -> Parts {
        let mut specs = Vec::new();
        if let Some(stats) = &self.stats {
            let stats = stats.clone();
            specs.push(spec(move || Box::new(stats.clone())));
        }
        if let Some(media) = &self.media {
            let (media, signal, state) = (media.clone(), self.signal.clone(), self.state.clone());
            let sent = self.media_sent.clone();
            let has_media = media.capabilities().contains(&"media");
            specs.push(spec(move || {
                Box::new(
                    MediaFeed::new(media.clone(), signal.clone(), state.clone())
                        .with_sent(sent.clone()),
                )
            }));
            // Lyrics follow what the media feed has sent; without media there is nothing to follow.
            if has_media && let Some(lyrics) = &self.lyrics {
                let (lyrics, sent) = (lyrics.clone(), self.media_sent.clone());
                specs.push(spec(move || {
                    Box::new(LyricsFeed::new(lyrics.clone(), sent.clone(), true))
                }));
            }
        }
        if let Some(lights) = &self.lights {
            let lights = lights.clone();
            specs.push(spec(move || Box::new(LightsFeed::new(lights.clone()))));
        }
        if let Some(claude) = &self.claude {
            let (claude, flash) = (claude.clone(), self.flash.clone());
            specs.push(spec(move || {
                let sink: Option<AlertSink> = flash.clone().map(|f| {
                    Arc::new(move |alerts: &[(String, _)], usage: bool| f.alert(alerts, usage))
                        as AlertSink
                });
                Box::new(ClaudeFeed::new(claude.clone(), sink))
            }));
        }
        if let Some(transit) = &self.transit {
            let transit = transit.clone();
            specs.push(spec(move || Box::new(TransitFeed::new(transit.clone()))));
        }
        if let Some(github) = &self.github {
            let github = github.clone();
            specs.push(spec(move || Box::new(GithubFeed::new(github.clone()))));
        }
        if let Some(countdowns) = &self.countdowns {
            let countdowns = countdowns.clone();
            specs.push(spec(move || {
                Box::new(CountdownsFeed::new(countdowns.clone()))
            }));
        }
        if let Some(uptime) = &self.uptime {
            let uptime = uptime.clone();
            specs.push(spec(move || Box::new(UptimeFeed::new(uptime.clone()))));
        }
        let feeds = FeedSet::new(specs);
        let diag = self.diag.clone();
        let mut handler = CompanionHandler::new(self.signal.clone())
            .with_warnings(self.handler_warnings.clone())
            .with_diag_sink(Box::new(move |clean| diag.record(clean)));
        let (mut config, mut extra_caps) = (None, Vec::new());
        if let Some(runner) = &self.runner {
            // Python advertised `shortcuts` whenever the runner existed, whatever the list held.
            extra_caps = runner.capabilities();
            config = Some(config_message(&self.shortcuts));
        }
        if let Some(dispatcher) = &self.dispatcher {
            dispatcher.set_refresher(feeds.refresher("media"));
            dispatcher.set_lights_refresher(feeds.refresher("lights"));
            handler = handler.with_dispatcher(dispatcher.clone());
        }
        Parts {
            feeds,
            extras: Extras::new(config, Arc::new(handler))
                .with_bad_messages(self.bad_messages.clone()),
            extra_caps,
        }
    }
}

/// The web client (a door for one `Service`) and clock a source needs, made only when one is
/// wanted (so that a computer with no Transit settings never builds an HTTPS client).
pub(crate) type Plumbing = Result<(Arc<dyn WebGet>, Arc<dyn Clock>), String>;

/// One source for the Transit tab, the one `TransitSection::source` names (the rule the settings
/// window shows too): the Transit app's API when `[transit_app]` has a key and stops, else
/// STM's (`[transit]`). `key` looks a secret up by name (only asked for when its section is in
/// config.toml). Anything wrong with the settings is logged here; a source with nothing to show
/// is None.
pub(crate) fn transit_source(
    cfg: &Config,
    dir: &Path,
    key: &dyn Fn(&str) -> Token,
    plumbing: &dyn Fn(Service) -> Plumbing,
) -> Option<Arc<dyn TransitRead>> {
    let mut notes = Vec::new();
    let section = cfg.transit(&mut notes);
    let app_key = section.app.as_ref().map(|_| key(secrets::TRANSIT.name));
    let stm_key = section.stm.as_ref().map(|_| key(secrets::STM.name));
    let saved = |k: &Option<Token>| k.as_ref().is_some_and(|k| !k.is_empty());
    let source = section.source(saved(&app_key), saved(&stm_key));
    let app = section
        .app
        .zip(app_key)
        .map(|(app, k)| TransitAppConfig::from_section(app, dir, k, &mut notes));
    let stm = section
        .stm
        .zip(stm_key)
        .map(|(stm, k)| StmConfig::from_section(stm, k, &mut notes));
    for note in notes {
        tracing::warn!("{note}");
    }
    enum Choice {
        App(TransitAppConfig),
        Stm(StmConfig),
    }
    let choice = match (source, app, stm) {
        (TransitSource::App, Some(app), _) => Choice::App(app),
        (TransitSource::Stm, _, Some(stm)) => Choice::Stm(stm),
        _ => return None,
    };
    let service = match choice {
        Choice::App(_) => Service::Transit,
        Choice::Stm(_) => Service::Stm,
    };
    let (web, clock) = match plumbing(service) {
        Ok(p) => p,
        Err(why) => {
            tracing::warn!("Transit is off: {why}");
            return None;
        }
    };
    let source: Arc<dyn TransitRead> = match choice {
        Choice::App(app) => Arc::new(TransitApp::new(app, web, clock)),
        Choice::Stm(stm) => Arc::new(StmTransit::new(stm, web, clock)),
    };
    source.available().then_some(source)
}

/// The GitHub source: `[github]` in config.toml with a token (looked up by name only when the
/// section is there). Without a token the source is off, as in Python (its capability is absent).
/// Anything wrong with the settings is logged here.
pub(crate) fn github_source(
    cfg: &Config,
    token: &dyn Fn(&str) -> Token,
    plumbing: &dyn Fn(Service) -> Plumbing,
) -> Option<Arc<Github>> {
    let mut notes = Vec::new();
    let Some(section) = cfg.github(&mut notes) else {
        for note in notes {
            tracing::warn!("{note}");
        }
        return None;
    };
    let config = GithubConfig::from_section(section, token(secrets::GITHUB.name), &mut notes);
    for note in notes {
        tracing::warn!("{note}");
    }
    if config.token.is_empty() {
        return None;
    }
    match plumbing(Service::Github) {
        Ok((web, clock)) => Some(Arc::new(Github::new(config, web, clock))),
        Err(why) => {
            tracing::warn!("GitHub is off: {why}");
            None
        }
    }
}

/// Govee's cloud, for the scenes of the lights: only when a Govee light is set up by device id
/// (an `ip` alone has nothing to ask Govee about) and a Govee API key exists (`govee-api-key` in
/// the keychain or `BUREAU_GOVEE_KEY`). The key is looked up only then, and goes nowhere but the
/// header of a request to Govee's own host (`Service::Govee`). None: no scenes, and no HTTPS
/// client is built.
pub(crate) fn govee_cloud_source(
    cfg: &Config,
    key: &dyn Fn(&str) -> Token,
    plumbing: &dyn Fn(Service) -> Plumbing,
) -> Option<Arc<dyn SceneCloud>> {
    let (configs, _skipped) = bureau_core::lights::lights(&cfg.rest);
    if !configs
        .iter()
        .any(|c| c.kind == "govee" && !c.device.is_empty())
    {
        return None;
    }
    let key = key("govee");
    if key.is_empty() {
        return None;
    }
    match plumbing(Service::Govee) {
        Ok((web, _clock)) => Some(Arc::new(GoveeCloud::new(key, web))),
        Err(why) => {
            tracing::warn!("light scenes are off: {why}");
            None
        }
    }
}

/// Synced lyrics: `[media] lyrics = true` in config.toml. None when it is off (no HTTPS client is
/// built then, and LRCLIB is never asked). The cache is `lyrics-cache.json` in `dir`.
pub(crate) fn lyrics_source(
    cfg: &Config,
    dir: &Path,
    plumbing: &dyn Fn(Service) -> Plumbing,
) -> Option<Arc<Lyrics>> {
    let config = LyricsConfig::from_table(&cfg.rest, dir);
    if !config.enabled {
        return None;
    }
    match plumbing(Service::Lrclib) {
        Ok((web, clock)) => Some(Arc::new(Lyrics::new(
            &config,
            Box::new(Lrclib::new(web)),
            clock,
        ))),
        Err(why) => {
            tracing::warn!("lyrics are off: {why}");
            None
        }
    }
}

/// The countdowns of `[countdowns]`: None when there is no calendar address and no date (no HTTPS
/// client is built then).
pub(crate) fn countdowns_source(
    cfg: &Config,
    plumbing: &dyn Fn() -> Plumbing,
) -> Option<Arc<Countdowns>> {
    let mut notes = Vec::new();
    let mut config = CountdownConfig::from_table(&cfg.rest, &mut notes);
    for note in notes {
        tracing::warn!("{note}");
    }
    if config.urls.is_empty() && config.events.is_empty() {
        return None;
    }
    // Dates written in config.toml need no network: only a feed address asks for a client.
    let (web, clock) = if config.urls.is_empty() {
        let web: Arc<dyn WebGet> = Arc::new(NoWeb);
        (web, Arc::new(SystemClock::new()) as Arc<dyn Clock>)
    } else {
        match plumbing() {
            Ok(p) => p,
            Err(why) => {
                // The dates written in config.toml need no network and still count.
                tracing::warn!("the calendar feeds are off: {why}");
                config.urls.clear();
                if config.events.is_empty() {
                    return None;
                }
                let web: Arc<dyn WebGet> = Arc::new(NoWeb);
                (web, Arc::new(SystemClock::new()) as Arc<dyn Clock>)
            }
        }
    };
    Some(Arc::new(Countdowns::new(config, web, clock)))
}

/// The web for a countdowns list with no calendar address: never asked.
struct NoWeb;

impl WebGet for NoWeb {
    fn get(
        &self,
        _url: &str,
        _headers: &[(&str, &str)],
        _max_bytes: usize,
        _timeout: std::time::Duration,
    ) -> Result<Vec<u8>, bureau_providers::web::WebError> {
        Err(bureau_providers::web::WebError::Failed(
            "no web door here".into(),
        ))
    }
}

/// The website checks of `[[sites]]`: None when there are none (no HTTPS client is built then).
pub(crate) fn uptime_source(
    cfg: &Config,
    probe: &dyn Fn() -> Result<Arc<dyn Probe>, String>,
) -> Option<Arc<Uptime>> {
    let mut notes = Vec::new();
    let sites = cfg.sites(&mut notes);
    for note in notes {
        tracing::warn!("{note}");
    }
    if sites.is_empty() {
        return None;
    }
    match probe() {
        Ok(probe) => Some(Arc::new(Uptime::new(sites, probe))),
        Err(why) => {
            tracing::warn!("the uptime checks are off: {why}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::claude_tracker::NoFocus;
    use bureau_core::config::parse;
    use bureau_core::feed::Outgoing;
    use bureau_core::session::BoardHandler;
    use bureau_providers::shortcut::tests_support::NoopRunner;
    use serde_json::json;

    fn assembly() -> Assembly {
        assembly_in(Path::new("."))
    }

    fn assembly_in(dir: &Path) -> Assembly {
        let cfg = parse("[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n").unwrap();
        Assembly::with_parts(
            None,
            &cfg,
            dir,
            None,
            Some(Arc::new(NoopRunner)),
            Arc::new(NoFocus),
            None,
            None,
        )
    }

    async fn tap(handler: &Arc<dyn BoardHandler>) -> serde_json::Value {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "shortcut", "id": "a"});
        handler.handle(
            bureau_core::protocol::Message::new("action", data.as_object().unwrap().clone()),
            tx,
        );
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Outgoing::Json(m) => serde_json::Value::Object(m.data),
            _ => panic!("a JSON reply"),
        }
    }

    #[tokio::test]
    async fn two_sessions_share_the_limiter() {
        let asm = assembly();
        let (first, second) = (asm.parts(), asm.parts());
        assert_eq!(tap(&first.extras.handler).await["ok"], json!(true));
        // a new session straight after: the same shortcut is still "too soon"
        assert_eq!(
            tap(&second.extras.handler).await["error"],
            json!("too soon")
        );
    }

    #[test]
    fn what_the_board_reports_is_kept_for_board_info() {
        let dir = tempfile::tempdir().unwrap();
        let asm = assembly_in(dir.path());
        let (tx, _rx) = tokio::sync::mpsc::channel(2);
        let data =
            json!({"firmware": "0.3.17", "reset_reason": "power-on", "rssi": -61, "junk": 1});
        asm.parts().extras.handler.handle(
            bureau_core::protocol::Message::new("diag", data.as_object().unwrap().clone()),
            tx,
        );
        let saved =
            bureau_core::board_info::read(&bureau_core::board_info::diag_path(dir.path())).unwrap();
        assert_eq!(saved["firmware"], json!("0.3.17"));
        assert_eq!(saved["rssi"], json!(-61));
        assert!(saved.contains_key("received_at"));
        assert!(
            !saved.contains_key("junk"),
            "only the known fields are kept"
        );
    }

    #[test]
    fn every_session_gets_the_same_log_budgets() {
        let asm = assembly();
        let (first, second) = (asm.parts(), asm.parts());
        assert!(Arc::ptr_eq(
            &first.extras.bad_messages,
            &second.extras.bad_messages
        ));
        assert!(Arc::ptr_eq(&first.extras.bad_messages, &asm.bad_messages));
    }

    #[test]
    fn every_session_gets_the_one_dispatcher() {
        let asm = assembly();
        let before = Arc::strong_count(asm.dispatcher.as_ref().unwrap());
        let parts = [asm.parts(), asm.parts()];
        assert_eq!(
            Arc::strong_count(asm.dispatcher.as_ref().unwrap()),
            before + 2,
            "each handler holds the same one"
        );
        drop(parts);
    }

    fn with_config(text: &str, runner: Option<Arc<dyn ShortcutRunner>>) -> Assembly {
        let cfg = parse(text).unwrap();
        Assembly::with_parts(
            None,
            &cfg,
            Path::new("."),
            None,
            runner,
            Arc::new(NoFocus),
            None,
            None,
        )
    }

    const DESK: &str = "[[lights]]
id = \"desk\"
kind = \"govee\"
ip = \"127.0.0.1\"
";

    #[test]
    fn lights_are_advertised_only_when_some_are_configured() {
        let caps = |text: &str| with_config(text, None).parts().feeds.capabilities();
        assert_eq!(caps(DESK), ["lights"]);
        assert!(caps("").is_empty());
        // Apple Home is refused by this build, a light with no settings too: nothing to show.
        let apple = "[[lights]]
id = \"bed\"
kind = \"apple\"
shortcut = \"Bed\"
";
        assert!(caps(apple).is_empty());
        assert!(
            caps(
                "[[lights]]
id = \"x\"
kind = \"govee\"
"
            )
            .is_empty()
        );
    }

    async fn light_reply(asm: &Assembly, id: &str) -> serde_json::Value {
        let handler = asm.parts().extras.handler;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "light", "id": id});
        handler.handle(
            bureau_core::protocol::Message::new("action", data.as_object().unwrap().clone()),
            tx,
        );
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Outgoing::Json(m) => serde_json::Value::Object(m.data),
            _ => panic!("a JSON reply"),
        }
    }

    #[tokio::test]
    async fn a_light_action_reaches_the_lights_even_with_no_shortcut_runner() {
        let asm = with_config(DESK, None);
        let r = light_reply(&asm, "nope:on").await;
        assert_eq!(
            (r["kind"].clone(), r["error"].clone()),
            (json!("light"), json!("unknown id"))
        );
        // With a runner too: the same.
        let asm = with_config(DESK, Some(Arc::new(NoopRunner)));
        assert_eq!(
            light_reply(&asm, "nope:on").await["error"],
            json!("unknown id")
        );
    }

    #[tokio::test]
    async fn without_lights_a_light_action_is_not_supported() {
        let asm = with_config("", Some(Arc::new(NoopRunner)));
        assert_eq!(
            light_reply(&asm, "desk:on").await["error"],
            json!("not supported")
        );
    }

    const CLAUDE_ON: &str = "[claude]
enabled = true
";

    fn claude_assembly(dir: &Path, text: &str) -> Assembly {
        let cfg = parse(text).unwrap();
        Assembly::with_parts(None, &cfg, dir, None, None, Arc::new(NoFocus), None, None)
    }

    async fn agent_reply(asm: &Assembly, id: &str) -> serde_json::Value {
        let handler = asm.parts().extras.handler;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "agent", "id": id});
        handler.handle(
            bureau_core::protocol::Message::new("action", data.as_object().unwrap().clone()),
            tx,
        );
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Outgoing::Json(m) => serde_json::Value::Object(m.data),
            _ => panic!("a JSON reply"),
        }
    }

    #[test]
    fn claude_is_advertised_only_when_enabled_and_makes_its_spool() {
        let dir = tempfile::tempdir().unwrap();
        let off = claude_assembly(dir.path(), "");
        assert!(off.parts().feeds.capabilities().is_empty());
        assert!(!dir.path().join("claude-spool").exists());
        let on = claude_assembly(dir.path(), CLAUDE_ON);
        assert_eq!(on.parts().feeds.capabilities(), ["claude"]);
        assert!(
            dir.path().join("claude-spool").is_dir(),
            "the hooks can write from now on"
        );
        let not_true = claude_assembly(
            dir.path(),
            "[claude]
enabled = 1
",
        );
        assert!(not_true.parts().feeds.capabilities().is_empty());
    }

    #[tokio::test]
    async fn an_agent_action_names_only_sessions_the_hooks_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let asm = claude_assembly(dir.path(), CLAUDE_ON);
        // no runner on this assembly: the agent action still has its dispatcher
        let r = agent_reply(&asm, "show:../../x").await;
        assert_eq!(
            (r["kind"].clone(), r["error"].clone()),
            (json!("agent"), json!("unknown id"))
        );
        let r = agent_reply(&asm, "show:deadbeef").await;
        assert_eq!(r["error"], json!("unknown id"), "well formed, but nobody's");
    }

    #[tokio::test]
    async fn without_claude_enabled_an_agent_action_is_unknown_too() {
        let asm = with_config("", Some(Arc::new(NoopRunner)));
        assert_eq!(
            agent_reply(&asm, "show:deadbeef").await["error"],
            json!("unknown id")
        );
    }

    // ---- the Transit tab ---------------------------------------------------------------

    use bureau_providers::web::{WebError, WebGet};
    use std::sync::Mutex;

    /// Remembers what was asked and answers with one canned reply.
    #[derive(Default)]
    struct Recorder {
        urls: Mutex<Vec<String>>,
        reply: Mutex<Option<Vec<u8>>>,
    }

    impl WebGet for Recorder {
        fn get(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _max: usize,
            _timeout: std::time::Duration,
        ) -> Result<Vec<u8>, WebError> {
            self.urls.lock().unwrap().push(url.to_string());
            self.reply
                .lock()
                .unwrap()
                .clone()
                .ok_or(WebError::Failed("nothing to say".into()))
        }
    }

    fn source(
        text: &str,
        keys: &[(&str, &str)],
        web: &Arc<Recorder>,
    ) -> Option<Arc<dyn TransitRead>> {
        let cfg = parse(text).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let keys: Vec<(String, String)> = keys
            .iter()
            .map(|(n, k)| (n.to_string(), k.to_string()))
            .collect();
        let web = web.clone();
        transit_source(
            &cfg,
            dir.path(),
            &move |name| {
                Token::new(
                    keys.iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, k)| k.clone())
                        .unwrap_or_default(),
                )
            },
            &move |_| {
                Ok((
                    web.clone() as Arc<dyn WebGet>,
                    Arc::new(SystemClock::new()) as Arc<dyn Clock>,
                ))
            },
        )
    }

    const APP: &str =
        "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n";
    const STM: &str = "[transit]\nmetro = true\n";

    fn caps(source: Option<Arc<dyn TransitRead>>) -> Vec<&'static str> {
        let cfg = parse("").unwrap();
        Assembly::with_parts(
            None,
            &cfg,
            Path::new("."),
            None,
            None,
            Arc::new(NoFocus),
            source,
            None,
        )
        .parts()
        .feeds
        .capabilities()
    }

    #[test]
    fn transit_is_advertised_only_with_a_key_and_something_to_show() {
        let web = Arc::new(Recorder::default());
        assert_eq!(caps(source(APP, &[("transit", "k")], &web)), ["transit"]);
        assert_eq!(
            caps(source(STM, &[("stm", "k")], &web)),
            ["transit"],
            "metro status alone is enough"
        );
        assert!(
            caps(source(APP, &[], &web)).is_empty(),
            "no key: the capability is absent"
        );
        assert!(caps(source(STM, &[], &web)).is_empty());
        assert!(
            caps(source("", &[("transit", "k"), ("stm", "k")], &web)).is_empty(),
            "no section"
        );
        assert!(
            caps(source("[transit_app]\n", &[("transit", "k")], &web)).is_empty(),
            "no stops"
        );
        assert!(
            web.urls.lock().unwrap().is_empty(),
            "choosing a source asks nothing"
        );
    }

    #[test]
    fn the_transit_app_wins_over_stm_when_it_is_set_up() {
        let web = Arc::new(Recorder::default());
        let both = format!("{APP}{STM}");
        let s = source(&both, &[("transit", "a"), ("stm", "b")], &web).unwrap();
        s.read();
        let urls = web.urls.lock().unwrap().clone();
        assert!(
            urls.len() == 1 && urls[0].starts_with(bureau_providers::transit::API),
            "{urls:?}"
        );
        // without the app's key it is STM's
        let web = Arc::new(Recorder::default());
        let s = source(&both, &[("stm", "b")], &web).unwrap();
        s.read();
        assert_eq!(
            web.urls.lock().unwrap()[0],
            bureau_providers::stm::STATUS_URL
        );
    }

    /// Each source asks for the door of its own service, so no door is shared between them.
    #[test]
    fn each_transit_source_gets_the_door_of_its_own_service() {
        let asked = Arc::new(Mutex::new(Vec::<Service>::new()));
        for (text, want) in [(APP, Service::Transit), (STM, Service::Stm)] {
            let (seen, cfg) = (asked.clone(), parse(text).unwrap());
            let _ = transit_source(
                &cfg,
                Path::new("."),
                &|_| Token::new("k"),
                &move |service| {
                    seen.lock().unwrap().push(service);
                    Err("stop here".into())
                },
            );
            assert_eq!(asked.lock().unwrap().pop(), Some(want), "{text}");
        }
    }

    /// The settings window's Transit label (`ConfigView`) names the source the companion runs,
    /// for every mix of sections and saved keys: both come from `TransitSection::source`.
    #[test]
    fn the_window_names_the_transit_source_that_runs() {
        let bad_hours =
            "[transit_app]\nhours = \"whenever\"\n[[transit_app.stops]]\nstop = \"STM:1\"\n";
        let quiet_stm = "[transit]\nmetro = false\n";
        let both = format!("{APP}{STM}");
        for text in [
            "",
            APP,
            STM,
            both.as_str(),
            bad_hours,
            quiet_stm,
            "[transit_app]\n",
        ] {
            for keys in [&[][..], &["transit"], &["stm"], &["transit", "stm"]] {
                let cfg = parse(text).unwrap();
                let ran = Arc::new(Mutex::new(None::<Service>));
                let seen = ran.clone();
                let _ = transit_source(
                    &cfg,
                    Path::new("."),
                    &|name| Token::new(if keys.contains(&name) { "k" } else { "" }),
                    &move |service| {
                        *seen.lock().unwrap() = Some(service);
                        Err("stop here".into())
                    },
                );
                let runs = match *ran.lock().unwrap() {
                    Some(Service::Transit) => "Transit app",
                    Some(Service::Stm) => "STM",
                    _ => "none",
                };
                let view = bureau_core::config_view::ConfigView::new(&cfg, &|n| keys.contains(&n));
                assert_eq!(view.transit.source, runs, "{text:?} with {keys:?}");
            }
        }
    }

    #[test]
    fn a_key_is_only_looked_up_for_a_section_that_is_there() {
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let cfg = parse("[transit]\n").unwrap();
        let _ = transit_source(
            &cfg,
            Path::new("."),
            &move |name| {
                seen.lock().unwrap().push(name.to_string());
                Token::new("k")
            },
            &|_| Err("stop here".into()),
        );
        assert_eq!(
            *asked.lock().unwrap(),
            ["stm"],
            "never the Transit app's, never GitHub's"
        );
    }

    #[test]
    fn wrong_hours_turn_the_source_off_instead_of_into_all_day() {
        let web = Arc::new(Recorder::default());
        let bad = format!("{APP}\n")
            .replace("[transit_app]", "[transit_app]\nhours = [\"weekdays 7-9\"]");
        assert!(source(&bad, &[("transit", "k")], &web).is_none());
        // ... and a [transit] with a key still works beside it
        let mixed = format!("{bad}{STM}");
        let s = source(&mixed, &[("transit", "k"), ("stm", "k")], &web);
        s.unwrap().read();
        assert_eq!(
            web.urls.lock().unwrap()[0],
            bureau_providers::stm::STATUS_URL
        );
    }

    #[test]
    fn no_http_client_means_no_transit_and_no_crash() {
        let cfg = parse(APP).unwrap();
        let s = transit_source(&cfg, Path::new("."), &|_| Token::new("k"), &|_| {
            Err("no client".into())
        });
        assert!(s.is_none());
    }

    #[test]
    fn a_reading_goes_out_as_a_transit_message_with_the_documented_shape() {
        let web = Arc::new(Recorder::default());
        // Everything but the departure time is what the Transit app answers with.
        let soon = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            + 4.5 * 60.0;
        *web.reply.lock().unwrap() = Some(
            json!({"route_departures": [{"global_stop_id": "STM:101878", "route_short_name": "117",
                "merged_itineraries": [{"closest_stop": {"stop_name": "O'Brien / de Salaberry"},
                    "schedule_items": [{"departure_time": soon}, {"departure_time": soon + 600.0}]}]}]})
            .to_string()
            .into_bytes(),
        );
        let s = source(APP, &[("transit", "k")], &web).unwrap();
        let mut feed = TransitFeed::new(s);
        use bureau_core::feed::Feed;
        let policy = feed.policy();
        assert!(policy.always && policy.backoff);
        let payload = feed.read().unwrap().unwrap();
        let message = bureau_core::protocol::Message::new("transit", payload);
        let decoded = bureau_core::protocol::Message::decode(&message.encode()).unwrap();
        assert_eq!(decoded.kind, "transit");
        assert_eq!(
            serde_json::Value::Object(decoded.data),
            json!({"departures": [{"route": "117", "label": "O'Brien / de Salaberry", "minutes": [4, 14]}]})
        );
    }

    // ---- the GitHub tab and the uptime list ---------------------------------------------

    use bureau_providers::uptime::{Outcome, State};
    use std::cell::Cell;

    /// (source, whether the token was looked up, whether the HTTPS plumbing was made).
    fn github_for(text: &str, token: &str) -> (Option<Arc<Github>>, bool, bool) {
        let cfg = parse(text).unwrap();
        let (asked, built) = (Cell::new(false), Cell::new(false));
        let got = github_source(
            &cfg,
            &|name| {
                assert_eq!(name, "github");
                asked.set(true);
                Token::new(token)
            },
            &|service| {
                assert_eq!(service, Service::Github, "GitHub's door is GitHub's");
                built.set(true);
                Ok((
                    Arc::new(Recorder::default()) as Arc<dyn WebGet>,
                    Arc::new(SystemClock::new()) as Arc<dyn Clock>,
                ))
            },
        );
        (got, asked.get(), built.get())
    }

    fn caps_of(asm: &Assembly) -> Vec<&'static str> {
        asm.parts().feeds.capabilities()
    }

    #[test]
    fn github_needs_its_section_and_a_token() {
        let (none, asked, built) = github_for(
            "[[shortcuts]]
id=\"a\"
kind=\"lock\"
",
            "t",
        );
        assert!(
            none.is_none() && !asked && !built,
            "no section: nothing is looked up"
        );
        let (none, asked, built) = github_for(
            "[github]
repos = [\"a/b\"]
",
            "",
        );
        assert!(
            none.is_none() && asked && !built,
            "no token: no client is made"
        );
        let (some, _, built) = github_for(
            "[github]
",
            "t",
        );
        assert!(
            some.is_some() && built,
            "a token alone is enough (no repos needed)"
        );

        let mut asm = with_config("", None);
        assert!(!caps_of(&asm).contains(&"github"));
        asm.github = some;
        assert_eq!(caps_of(&asm), ["github"]);
    }

    struct Always;

    impl Probe for Always {
        fn probe_all(&self, urls: &[String], _: std::time::Duration) -> Vec<Outcome> {
            vec![
                Outcome {
                    state: State::Up,
                    ms: 7
                };
                urls.len()
            ]
        }
    }

    fn uptime_for(text: &str) -> (Option<Arc<Uptime>>, bool) {
        let cfg = parse(text).unwrap();
        let built = Cell::new(false);
        let got = uptime_source(&cfg, &|| {
            built.set(true);
            Ok(Arc::new(Always) as Arc<dyn Probe>)
        });
        (got, built.get())
    }

    #[test]
    fn uptime_needs_sites_and_builds_nothing_without_them() {
        let (none, built) = uptime_for("");
        assert!(none.is_none() && !built);
        let (none, built) = uptime_for(
            "[[sites]]
name = \"no url\"
",
        );
        assert!(
            none.is_none() && !built,
            "an entry without a url is left out"
        );
        let (some, built) = uptime_for(
            "[[sites]]
url = \"https://example.com\"
",
        );
        assert!(built);
        let mut asm = with_config("", None);
        asm.uptime = some;
        assert_eq!(caps_of(&asm), ["uptime"]);
        use bureau_core::feed::Feed;
        let mut feed = UptimeFeed::new(asm.uptime.clone().unwrap());
        let payload = feed.read().unwrap().unwrap();
        assert_eq!(
            serde_json::Value::Object(payload),
            json!({"sites": [{"name": "example.com", "up": true, "state": "up", "ms": 7}]})
        );
    }
    // ---- lyrics and countdowns ----------------------------------------------------------

    use bureau_core::actions::{ActionError, MediaCommand};
    use bureau_providers::NowPlaying;

    /// A player that says `media` and nothing is playing.
    struct Player;

    impl MediaProvider for Player {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["media"]
        }
        fn now_playing(&self) -> NowPlaying {
            NowPlaying::default()
        }
        fn control(&self, _c: MediaCommand) -> Result<(), ActionError> {
            Ok(())
        }
    }

    fn lyrics_for(text: &str) -> (Option<Arc<Lyrics>>, Vec<Service>) {
        let cfg = parse(text).unwrap();
        let built = std::cell::RefCell::new(Vec::new());
        let got = lyrics_source(&cfg, Path::new("."), &|service| {
            built.borrow_mut().push(service);
            Ok((
                Arc::new(NoWeb) as Arc<dyn WebGet>,
                Arc::new(SystemClock::new()) as Arc<dyn Clock>,
            ))
        });
        (got, built.into_inner())
    }

    #[test]
    fn lyrics_are_off_unless_the_setting_is_true_and_then_only_lrclibs_door_is_made() {
        for off in [
            "",
            "[media]\n",
            "[media]\nlyrics = false\n",
            "[media]\nlyrics = \"yes\"\n",
        ] {
            let (none, built) = lyrics_for(off);
            assert!(none.is_none() && built.is_empty(), "{off:?}");
        }
        let (some, built) = lyrics_for("[media]\nlyrics = true\n");
        assert!(some.is_some_and(|l| l.enabled()));
        assert_eq!(built, [Service::Lrclib]);
        let none = lyrics_source(
            &parse("[media]\nlyrics = true\n").unwrap(),
            Path::new("."),
            &|_| Err("no client".into()),
        );
        assert!(none.is_none(), "no HTTPS client: no lyrics, no crash");
    }

    fn assembly_with(text: &str, media: bool, lyrics: bool) -> Assembly {
        let cfg = parse(text).unwrap();
        let player: Option<Arc<dyn MediaProvider>> = media.then(|| Arc::new(Player) as _);
        let mut asm = Assembly::with_parts(
            None,
            &cfg,
            Path::new("."),
            player,
            None,
            Arc::new(NoFocus),
            None,
            None,
        );
        if lyrics {
            asm.lyrics = lyrics_source(&cfg, Path::new("."), &|_| {
                Ok((
                    Arc::new(NoWeb) as Arc<dyn WebGet>,
                    Arc::new(SystemClock::new()) as Arc<dyn Clock>,
                ))
            });
        }
        asm
    }

    #[test]
    fn media_lyrics_is_advertised_only_with_the_setting_and_a_player() {
        let on = "[media]\nlyrics = true\n";
        assert_eq!(
            caps_of(&assembly_with(on, true, true)),
            ["media", "media.art", "media.lyrics"]
        );
        assert_eq!(
            caps_of(&assembly_with("", true, true)),
            ["media", "media.art"]
        );
        assert!(
            caps_of(&assembly_with(on, false, true)).is_empty(),
            "no media here: no lyrics either"
        );
    }

    fn countdowns_for(text: &str) -> (Option<Arc<Countdowns>>, bool) {
        let cfg = parse(text).unwrap();
        let built = Cell::new(false);
        let got = countdowns_source(&cfg, &|| {
            built.set(true);
            Ok((
                Arc::new(NoWeb) as Arc<dyn WebGet>,
                Arc::new(SystemClock::new()) as Arc<dyn Clock>,
            ))
        });
        (got, built.get())
    }

    #[test]
    fn countdowns_need_a_feed_or_a_date_and_a_client_only_for_a_feed() {
        let (none, built) = countdowns_for("");
        assert!(none.is_none() && !built);
        let (none, built) = countdowns_for("[countdowns]\ndays = 30\n");
        assert!(none.is_none() && !built, "nothing to count down to");
        let (none, _) = countdowns_for("[[countdowns.events]]\ntitle = \"x\"\n");
        assert!(none.is_none(), "an event without a date is left out");
        let (dates, built) = countdowns_for(
            "[countdowns]\ndays = 2000000\n[[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n",
        );
        assert!(dates.is_some() && !built, "dates need no network");
        let (feed, built) = countdowns_for("[countdowns]\nurls = [\"https://x/a.ics\"]\n");
        assert!(feed.is_some() && built);
        let mut asm = with_config("", None);
        asm.countdowns = dates;
        assert_eq!(caps_of(&asm), ["countdowns"]);
        use bureau_core::feed::Feed;
        let mut f =
            bureau_providers::countdowns::CountdownsFeed::new(asm.countdowns.clone().unwrap());
        let p = f.read().unwrap().unwrap();
        let event = &p["events"][0];
        assert_eq!(
            (event["title"].as_str(), event["date"].as_str()),
            (Some("Launch"), Some("2999-12-15"))
        );
        let none = countdowns_source(
            &parse("[countdowns]\nurls = [\"https://x\"]\n").unwrap(),
            &|| Err("no client".into()),
        );
        assert!(
            none.is_none(),
            "no HTTPS client: no calendar feeds, no crash"
        );
        // ...but the dates in config.toml survive it
        let kept = countdowns_source(
            &parse(
                "[countdowns]\ndays = 2000000\nurls = [\"https://x\"]\n\
                 [[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n",
            )
            .unwrap(),
            &|| Err("no client".into()),
        )
        .expect("the dates are still counted down to");
        assert_eq!(
            bureau_providers::countdowns::CountdownsFeed::new(kept).capabilities(),
            ["countdowns"]
        );
    }

    // ---- Govee's cloud, for light scenes ---------------------------------------------------

    /// (the cloud, whether the key was looked up, whether the HTTPS plumbing was made).
    fn govee_cloud_for(text: &str, key: &str) -> (bool, bool, bool) {
        let cfg = parse(text).unwrap();
        let (asked, built) = (Cell::new(false), Cell::new(false));
        let got = govee_cloud_source(
            &cfg,
            &|name| {
                assert_eq!(name, "govee");
                asked.set(true);
                Token::new(key)
            },
            &|service| {
                assert_eq!(service, Service::Govee, "Govee's door is Govee's");
                built.set(true);
                Ok((
                    Arc::new(NoWeb) as Arc<dyn WebGet>,
                    Arc::new(SystemClock::new()) as Arc<dyn Clock>,
                ))
            },
        );
        (got.is_some(), asked.get(), built.get())
    }

    const BY_DEVICE: &str = "[[lights]]\nid = \"desk\"\nkind = \"govee\"\ndevice = \"AA:BB\"\n";

    #[test]
    fn the_cloud_is_made_for_a_light_set_up_by_device_id_with_a_key() {
        assert_eq!(govee_cloud_for(BY_DEVICE, "k"), (true, true, true));
    }

    #[test]
    fn without_a_key_or_a_light_that_needs_one_nothing_is_looked_up_or_built() {
        // No key: asked, nothing built.
        assert_eq!(govee_cloud_for(BY_DEVICE, ""), (false, true, false));
        // An ip alone has no device id to ask Govee about; Apple lights and no lights: the key is
        // never even read.
        for text in [
            "[[lights]]\nid = \"d\"\nkind = \"govee\"\nip = \"10.0.0.5\"\n",
            "[[lights]]\nid = \"b\"\nkind = \"apple\"\non = \"a\"\noff = \"b\"\n",
            "",
        ] {
            assert_eq!(govee_cloud_for(text, "k"), (false, false, false), "{text}");
        }
    }

    #[test]
    fn a_failing_https_client_leaves_the_lights_without_scenes() {
        let cfg = parse(BY_DEVICE).unwrap();
        let got = govee_cloud_source(&cfg, &|_| Token::new("k"), &|_| Err("no client".into()));
        assert!(got.is_none());
    }
}
