//! Claude Code: the agent sessions the hooks record (`[claude] enabled = true`), sent as `claude`;
//! the `flash_lights` that turn a colour when a session needs you; and "Show on PC" (`agent`
//! actions), which raises a session's terminal window.
//!
//! The tracker (its sessions are kept across sessions of the board) and the handler's allowance
//! outlive a session. The flash belongs here: it is what the Claude feed does with its alerts,
//! through the lights it is given.

use std::sync::Arc;
use std::time::Duration;

use bureau_core::actions::{ActionError, ActionKind};
use bureau_core::claude::is_session_id;
use bureau_core::claude_tracker::{AlertSink, Claude, ClaudeConfig, ClaudeFeed, POLL_EVERY};
use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use governor::{DefaultDirectRateLimiter, Quota};

use super::{Integration, Outside, Report, Upkeep};
use crate::dispatch::{Acting, ActionHandler};
use crate::flash::FlashLights;
use crate::lane::{ACTION_TIMEOUT, Lane};
use crate::lights::Lights;

/// The name its report carries (`bureau doctor` finds the report by it).
pub const NAME: &str = "Claude";

pub struct ClaudeIntegration {
    claude: Arc<Claude>,
    flash: Option<Arc<FlashLights>>,
    handler: Arc<AgentHandler>,
}

impl ClaudeIntegration {
    /// On when `[claude] enabled = true` (the boolean), with the lights it flashes and the
    /// reader's notes about them. Reads nothing from the spool and makes no folder.
    pub fn report(cfg: &Config, _outside: &Outside) -> Report {
        let mut notes = Vec::new();
        let config = cfg.claude(&mut notes);
        if !config.enabled {
            return Report::not_configured(
                NAME,
                "off ([claude] enabled = true in config.toml turns it on)",
            )
            .with_warnings(notes);
        }
        let mut lines = vec!["on: the agent sessions Claude Code's hooks record".to_string()];
        if !config.flash_lights.is_empty() {
            let ids: Vec<String> = config
                .flash_lights
                .iter()
                .map(|id| printable(id, 32))
                .collect();
            lines.push(format!(
                "flashes {} when a session needs you",
                ids.join(", ")
            ));
        }
        Report::on(NAME, lines).with_warnings(notes)
    }

    /// Absent unless `[claude] enabled = true`. Starts the tracker: the hooks write to its
    /// spool from now on. `lights` are the configured lights its `flash_lights` name.
    pub fn open(
        cfg: &Config,
        outside: &Outside,
        lights: Option<Arc<Lights>>,
    ) -> (Report, Option<Self>) {
        let report = Self::report(cfg, outside);
        report.log_warnings();
        if !report.is_on() {
            return (report, None);
        }
        let config = ClaudeConfig::from_config(&cfg.rest, outside.dir);
        let flash = FlashLights::new(lights, config.flash_lights.clone(), config.usage_alert_pct);
        let claude = Arc::new(Claude::new(config, outside.os.focus.clone()));
        claude.start();
        (report, Some(Self::of(claude, flash)))
    }

    /// Over a tracker built some other way.
    pub fn of(claude: Arc<Claude>, flash: Option<Arc<FlashLights>>) -> Self {
        Self {
            handler: Arc::new(AgentHandler::new(claude.clone())),
            claude,
            flash,
        }
    }
}

impl Integration for ClaudeIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let (claude, flash) = (self.claude.clone(), self.flash.clone());
        vec![(
            spec(move || {
                let sink: Option<AlertSink> = flash.clone().map(|f| {
                    Arc::new(move |alerts: &[(String, _)], usage: bool| f.alert(alerts, usage))
                        as AlertSink
                });
                Box::new(ClaudeFeed::new(claude.clone(), sink))
            }),
            Refresher::new(),
        )]
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }

    /// The spool is read for the companion's whole life: the feed only reports.
    fn upkeep(&self) -> Option<Upkeep> {
        let claude = self.claude.clone();
        Some(Upkeep {
            every: POLL_EVERY,
            work: Arc::new(move || claude.poll()),
        })
    }
}

/// `agent` actions, `show:<8 hex>`: brings that session's terminal window to the front. Only the
/// session's id comes from the board: the tracker looks it up in what its own hooks recorded, so
/// an id it doesn't know is refused and the window is found from process ids the hook wrote,
/// never from anything the board sent. At most one a second, whoever asks; one worker.
pub struct AgentHandler {
    claude: Arc<Claude>,
    gap: DefaultDirectRateLimiter,
    lane: Lane,
    limit: Duration,
    warnings: WarnBudget,
}

impl AgentHandler {
    pub fn new(claude: Arc<Claude>) -> Self {
        Self {
            claude,
            gap: DefaultDirectRateLimiter::direct(
                Quota::with_period(bureau_core::actions::SHORTCUT_GAP).unwrap(),
            ),
            lane: Lane::default(),
            limit: ACTION_TIMEOUT,
            warnings: WarnBudget::default(),
        }
    }

    async fn run(&self, id: &str) -> Result<(), ActionError> {
        let (verb, sid) = id.split_once(':').unwrap_or((id, ""));
        if verb != "show" || !is_session_id(sid) {
            // only `show:<8 hex>` is a thing
            self.warnings
                .warn(format_args!("unknown agent action {}", printable(id, 32)));
            return Err(ActionError::new("unknown id"));
        }
        if self.gap.check().is_err() {
            return Err(ActionError::new("too soon"));
        }
        let permit = self.lane.enter(&self.warnings)?;
        let (claude, sid) = (self.claude.clone(), sid.to_string());
        permit.run(self.limit, move || claude.show(&sid)).await
    }
}

impl ActionHandler for AgentHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Agent
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(self.run(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Internet;
    use super::super::testing::{act, caps, no_key, outside};
    use super::*;
    use bureau_core::config::parse;
    use std::sync::Mutex;

    fn open(dir: &std::path::Path, text: &str) -> Option<ClaudeIntegration> {
        let cfg = parse(text).unwrap();
        ClaudeIntegration::open(&cfg, &outside(dir, &no_key, Internet::offline()), None).1
    }

    /// Nobody is signed in and no feed runs: the upkeep alone reads the spool.
    #[test]
    fn the_upkeep_reads_the_spool_with_no_feed_running() {
        let dir = tempfile::tempdir().unwrap();
        let claude = open(dir.path(), "[claude]\nenabled = true\n").unwrap();
        let spool = dir.path().join("claude-spool");
        let hook = serde_json::json!({
            "session_id": "1e98f4c7", "cwd": "/work/app",
            "hook_event_name": "UserPromptSubmit"
        });
        let ev = bureau_core::claude::hook_event(&hook, bureau_core::claude::now_seconds(), None)
            .unwrap();
        bureau_core::claude::write_event(&ev, &spool).unwrap();
        let upkeep = claude
            .upkeep()
            .expect("the agent events are read all along");
        assert_eq!(upkeep.every, POLL_EVERY);
        (upkeep.work)();
        let now = bureau_core::claude::now_seconds();
        let data = claude.claude.lock().report(now).unwrap();
        assert_eq!(data["sessions"][0]["state"], "working");
        assert!(
            std::fs::read_dir(&spool).unwrap().next().is_none(),
            "consumed once"
        );
    }

    #[test]
    fn the_report_says_on_with_the_lights_it_flashes_or_how_to_turn_it_on() {
        let dir = tempfile::tempdir().unwrap();
        let report = |text: &str| {
            let cfg = parse(text).unwrap();
            ClaudeIntegration::report(&cfg, &outside(dir.path(), &no_key, Internet::offline()))
        };
        assert_eq!(
            report("[claude]\nenabled = 1\n"),
            Report::not_configured(
                "Claude",
                "off ([claude] enabled = true in config.toml turns it on)"
            )
        );
        let on = report("[claude]\nenabled = true\nflash_lights = [\"desk\", \"tv\"]\n");
        assert!(on.is_on());
        assert_eq!(
            on.lines,
            [
                "on: the agent sessions Claude Code's hooks record",
                "flashes desk, tv when a session needs you"
            ]
        );
        assert_eq!(
            on.warnings.len(),
            2,
            "neither light is configured: {:?}",
            on.warnings
        );
        assert!(on.warnings[0].contains("names no light: desk"));
        assert!(
            !dir.path().join("claude-spool").exists(),
            "the report makes no spool"
        );
    }

    #[test]
    fn claude_is_there_only_when_enabled_and_then_makes_its_spool() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open(dir.path(), "").is_none());
        assert!(
            open(dir.path(), "[claude]\nenabled = 1\n").is_none(),
            "only true"
        );
        assert!(!dir.path().join("claude-spool").exists());
        let on = open(dir.path(), "[claude]\nenabled = true\n").unwrap();
        assert_eq!(caps(&on), ["claude"]);
        assert_eq!(on.handler().unwrap().kind(), ActionKind::Agent);
        assert!(
            dir.path().join("claude-spool").is_dir(),
            "the hooks can write from now on"
        );
    }

    /// A focus that records the windows it was asked to raise.
    #[derive(Default)]
    struct Windows {
        shown: Mutex<Vec<Vec<u32>>>,
        result: Option<ActionError>,
    }
    impl bureau_core::claude_tracker::Focus for Windows {
        fn available(&self) -> bool {
            true
        }
        fn foreground_pid(&self) -> Option<u32> {
            None
        }
        fn matches_process(
            &self,
            _pid: u32,
            _times: &std::collections::BTreeMap<String, u64>,
        ) -> bool {
            true
        }
        fn needs_times(&self) -> bool {
            false
        }
        fn show(
            &self,
            pids: &[u32],
            _times: &std::collections::BTreeMap<String, u64>,
        ) -> Result<(), ActionError> {
            self.shown.lock().unwrap().push(pids.to_vec());
            self.result.map_or(Ok(()), Err)
        }
    }

    /// A tracker that knows one session ("1e98f4c7", terminal process 77).
    fn with_agent(focus: Arc<Windows>) -> AgentHandler {
        use bureau_core::claude::Event;
        let cfg = ClaudeConfig::new(".".into());
        let claude = Arc::new(Claude::new(cfg, focus));
        claude.lock().apply(&Event {
            ts: 1.0,
            event: "Stop".into(),
            session: Some("1e98f4c7".into()),
            pids: Some(vec![77]),
            ..Event::default()
        });
        AgentHandler::new(claude)
    }

    #[tokio::test]
    async fn show_raises_the_window_of_a_session_the_tracker_knows() {
        let focus = Arc::new(Windows::default());
        let h = with_agent(focus.clone());
        assert_eq!(act(&h, "show:1e98f4c7").await, Ok(()));
        assert_eq!(*focus.shown.lock().unwrap(), [vec![77]]);
    }

    #[tokio::test]
    async fn show_refuses_malformed_and_unknown_ids_before_touching_a_window() {
        let focus = Arc::new(Windows::default());
        let h = with_agent(focus.clone());
        for bad in [
            "show:",
            "show:1E98F4C7",
            "show:1e98f4c7:x",
            "show:1e98f4c",
            "show:../../x",
            "hide:1e98f4c7",
            "1e98f4c7",
            "",
            "show:77",
        ] {
            assert_eq!(
                act(&h, bad).await,
                Err(ActionError::new("unknown id")),
                "{bad:?}"
            );
        }
        // well formed, but nobody's session
        assert_eq!(
            act(&h, "show:deadbeef").await,
            Err(ActionError::new("unknown id"))
        );
        assert!(focus.shown.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn show_is_at_most_once_a_second_and_says_why_it_failed() {
        let focus = Arc::new(Windows {
            result: Some(ActionError::new("not found")),
            ..Windows::default()
        });
        let h = with_agent(focus.clone());
        assert_eq!(
            act(&h, "show:1e98f4c7").await,
            Err(ActionError::new("not found"))
        );
        assert_eq!(
            act(&h, "show:1e98f4c7").await,
            Err(ActionError::new("too soon"))
        );
        assert_eq!(focus.shown.lock().unwrap().len(), 1);
    }
}
