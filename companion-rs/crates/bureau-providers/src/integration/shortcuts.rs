//! The shortcuts: the `[[shortcuts]]` of config.toml, the only things the board can ask to start,
//! sent in `config` before anything else; a tap runs the one with that id (`shortcut` actions).
//! Available wherever the OS has a shortcut runner, whatever the list holds (Python advertised
//! `shortcuts` whenever the runner existed). With a `mic` key in the list the board is also told
//! whether the microphone is muted (`mic`), so that it can mark the key.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, ActionKind, RateLimiter};
use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::protocol::Message;
use bureau_core::shortcuts::{Shortcut, ShortcutKind, config_message};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;

use super::{Integration, Outside, Report};
use crate::dispatch::{Acting, ActionHandler};
use crate::lane::{ACTION_TIMEOUT, Lane};
use crate::mic::{self, MicFeed, Microphones};
use crate::shortcut::{ShortcutRunner, unquoted_path_with_space};

const NAME: &str = "Shortcuts";

pub struct ShortcutsIntegration {
    runner: Arc<dyn ShortcutRunner>,
    /// The microphones, where this OS has them: the microphone key and its feed need them.
    mics: Option<Arc<dyn Microphones>>,
    list: Vec<Shortcut>,
    handler: Arc<ShortcutsHandler>,
}

impl ShortcutsIntegration {
    /// On wherever the OS has a shortcut runner, with how many shortcuts; what the reader noted,
    /// and a `command` whose program is an unquoted path with a space, are warnings (named by id,
    /// never their target).
    pub fn report(cfg: &Config, outside: &Outside) -> Report {
        if outside.os.shortcuts.is_none() {
            return Report::unavailable(NAME, "not supported on this OS yet");
        }
        let mut warnings = Vec::new();
        let list = cfg.shortcuts(&mut warnings);
        let n = list.len();
        warnings.extend(
            list.iter()
                .filter(|s| s.kind == ShortcutKind::Command && unquoted_path_with_space(&s.target))
                .map(|s| {
                    format!(
                        "command shortcut {} runs an unquoted path with a space; quote the program",
                        printable(&s.id, 32)
                    )
                }),
        );
        Report::on(
            NAME,
            vec![format!("{n} shortcut{}", if n == 1 { "" } else { "s" })],
        )
        .with_warnings(warnings)
    }

    /// Absent on an OS with no shortcut runner.
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let report = Self::report(cfg, outside);
        report.log_warnings();
        let Some(runner) = outside.os.shortcuts.clone() else {
            return (report, None);
        };
        let list = cfg.shortcuts(&mut Vec::new()); // the report has the notes
        let mut handler = ShortcutsHandler::new(list.clone(), runner.clone());
        if let Some(mics) = outside.os.mics.clone() {
            handler = handler.with_mics(mics);
        }
        let integration = Self {
            handler: Arc::new(handler),
            runner,
            mics: outside.os.mics.clone(),
            list,
        };
        (report, Some(integration))
    }
}

impl Integration for ShortcutsIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let Some(mics) = self.mics.clone() else {
            return Vec::new();
        };
        if !self.list.iter().any(|s| s.kind == ShortcutKind::Mic) {
            return Vec::new(); // nothing on the board would show it
        }
        vec![(
            spec(move || Box::new(MicFeed::new(mics.clone()))),
            self.handler.mic.clone(),
        )]
    }

    fn capabilities(&self) -> Vec<&'static str> {
        self.runner.capabilities()
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }

    fn config(&self) -> Option<Message> {
        Some(config_message(&self.list))
    }
}

/// `shortcut` actions: the id is looked up in the configured list. A control runs at most once a
/// second and five times in ten seconds (`RateLimiter`, PROTOCOL.md "too soon"); one worker for
/// every shortcut.
pub struct ShortcutsHandler {
    shortcuts: Vec<Shortcut>,
    runner: Arc<dyn ShortcutRunner>,
    limiter: Mutex<RateLimiter>,
    lane: Lane,
    limit: Duration,
    warnings: WarnBudget,
    /// Makes `mic` go out at once after a microphone key.
    mic: Refresher,
    /// What a microphone key mutes; none: the key is "not supported".
    mics: Option<Arc<dyn Microphones>>,
}

impl ShortcutsHandler {
    pub fn new(shortcuts: Vec<Shortcut>, runner: Arc<dyn ShortcutRunner>) -> Self {
        Self {
            shortcuts,
            runner,
            limiter: Mutex::new(RateLimiter::default()),
            lane: Lane::default(),
            limit: ACTION_TIMEOUT,
            warnings: WarnBudget::default(),
            mic: Refresher::new(),
            mics: None,
        }
    }

    pub fn with_mics(mut self, mics: Arc<dyn Microphones>) -> Self {
        self.mics = Some(mics);
        self
    }

    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    async fn run(&self, id: &str) -> Result<(), ActionError> {
        let found = self.shortcuts.iter().find(|s| s.id == id).cloned();
        let shortcut = found.ok_or_else(|| {
            self.warnings.warn(format_args!(
                "board asked for unknown shortcut {}",
                printable(id, 32)
            ));
            ActionError::new("unknown id")
        })?;
        // Under one lock, with nothing awaited: ask the limiter first (a quick second tap is
        // "too soon", as PROTOCOL.md says, even while the first worker still holds the lane),
        // then the lane (a call refused for a stuck worker must not use up the burst), and only
        // then record the launch.
        let permit = {
            let mut limiter = self
                .limiter
                .lock()
                .map_err(|_| ActionError::new("failed"))?;
            let now = Instant::now();
            limiter.peek(("shortcut", id), now)?;
            let permit = self.lane.enter(&self.warnings)?;
            limiter.record(("shortcut", id), now);
            permit
        };
        let runner = self.runner.clone();
        let is_mic = shortcut.kind == ShortcutKind::Mic;
        let mics = self.mics.clone();
        let done = permit
            .run(self.limit, move || match (shortcut.kind, mics) {
                (ShortcutKind::Mic, Some(mics)) => mic::toggle(&*mics),
                (ShortcutKind::Mic, None) => Err(ActionError::new("not supported")),
                _ => runner.run(&shortcut),
            })
            .await;
        if is_mic {
            self.mic.refresh(); // what the microphone says now, done or not
        }
        done
    }
}

impl ActionHandler for ShortcutsHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Shortcut
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(self.run(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{act, caps, every_key};
    use super::super::{Internet, Os};
    use super::*;
    use crate::mic::tests_support::Fake;
    use bureau_core::config::parse;
    use std::path::Path;

    #[derive(Default)]
    struct Runner {
        ran: Mutex<Vec<String>>,
        fail: Option<ActionError>,
        slow: bool,
    }
    impl ShortcutRunner for Runner {
        fn vk_for_char(&self, _c: char) -> Option<u8> {
            None
        }
        fn send_keys(&self, _v: &[u8]) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_url(&self, _u: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_app(&self, a: &str) -> Result<(), ActionError> {
            if self.slow {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.ran.lock().unwrap().push(a.into());
            self.fail.map_or(Ok(()), Err)
        }
        fn run_command(&self, _l: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            Ok(())
        }
    }

    fn app(id: &str, target: &str) -> Shortcut {
        Shortcut {
            id: id.into(),
            label: id.into(),
            kind: ShortcutKind::App,
            target: target.into(),
            icon: String::new(),
        }
    }

    fn handler(runner: Arc<Runner>, timeout_ms: u64) -> ShortcutsHandler {
        ShortcutsHandler::new(vec![app("notes", "notepad"), app("calc", "calc")], runner)
            .with_timeout(Duration::from_millis(timeout_ms))
    }

    fn open(text: &str, runner: Option<Arc<dyn ShortcutRunner>>) -> Option<ShortcutsIntegration> {
        open_with(text, runner, None)
    }

    fn open_with(
        text: &str,
        runner: Option<Arc<dyn ShortcutRunner>>,
        mics: Option<Arc<dyn Microphones>>,
    ) -> Option<ShortcutsIntegration> {
        let cfg = parse(text).unwrap();
        let outside = Outside {
            dir: Path::new("."),
            secret: &every_key,
            internet: Internet::offline(),
            os: Os {
                shortcuts: runner,
                mics,
                ..Os::none()
            },
        };
        let (report, got) = ShortcutsIntegration::open(&cfg, &outside);
        assert_eq!(report.is_on(), got.is_some(), "{report:?}");
        got
    }

    /// How many, and each risky `command` by id only (never its target).
    #[test]
    fn the_report_counts_shortcuts_and_names_risky_commands_by_id_only() {
        let report = |text: &str, runner: bool| {
            let outside = Outside {
                dir: Path::new("."),
                secret: &every_key,
                internet: Internet::offline(),
                os: Os {
                    shortcuts: runner
                        .then(|| Arc::new(Runner::default()) as Arc<dyn ShortcutRunner>),
                    ..Os::none()
                },
            };
            ShortcutsIntegration::report(&parse(text).unwrap(), &outside)
        };
        assert_eq!(
            report("", false),
            Report::unavailable("Shortcuts", "not supported on this OS yet")
        );
        let r = report(
            r#"[[shortcuts]]
id = "bad"
kind = "command"
target = 'C:\Program Files\X\x.exe --a'
[[shortcuts]]
id = "good"
kind = "command"
target = '"C:\Program Files\X\x.exe" --a'
[[shortcuts]]
id = "app"
kind = "app"
target = 'C:\Program Files\X\x.exe'
[[shortcuts]]
kind = "url"
target = "https://x.example/?key=SECRET"
"#,
            true,
        );
        assert_eq!(r.lines, ["3 shortcuts"]);
        assert_eq!(
            r.warnings,
            [
                "shortcut 4: it has no id (text in quotes); it is left out",
                "command shortcut bad runs an unquoted path with a space; quote the program"
            ]
        );
    }

    #[test]
    fn there_is_a_shortcuts_integration_wherever_there_is_a_runner() {
        assert!(open("[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n", None).is_none());
        let empty = open("", Some(Arc::new(Runner::default()))).unwrap();
        assert_eq!(caps(&empty), ["shortcuts"], "whatever the list holds");
        let one = open(
            "[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n",
            Some(Arc::new(Runner::default())),
        )
        .unwrap();
        let config = one.config().unwrap();
        assert_eq!(config.kind, "config");
        assert_eq!(config.data["shortcuts"][0]["id"], "a");
        assert!(one.feeds().is_empty());
        assert_eq!(one.handler().unwrap().kind(), ActionKind::Shortcut);
    }

    #[tokio::test]
    async fn a_microphone_key_mutes_and_its_state_is_a_feed() {
        let mics = Arc::new(Fake::of(&[Some(false)]));
        let text = "[[shortcuts]]\nid = \"mute\"\nkind = \"mic\"\n";
        let i = open_with(text, Some(Arc::new(Runner::default())), Some(mics.clone())).unwrap();
        let mut feed = (i.feeds().remove(0).0)();
        assert_eq!(feed.name(), "mic");
        assert_eq!(
            feed.round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap()["muted"],
            false
        );
        let h = i.handler().unwrap();
        assert_eq!(act(&*h, "mute").await, Ok(()));
        assert_eq!(
            feed.round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap()["muted"],
            true
        );
        assert_eq!(mics.state(), [Some(true)]);
        assert_eq!(caps(&i), ["shortcuts"], "mic adds no capability");
    }

    #[tokio::test]
    async fn without_microphones_the_key_is_not_supported_and_there_is_no_feed() {
        let text = "[[shortcuts]]\nid = \"mute\"\nkind = \"mic\"\n";
        let i = open(text, Some(Arc::new(Runner::default()))).unwrap();
        assert!(i.feeds().is_empty());
        assert_eq!(
            act(&*i.handler().unwrap(), "mute").await,
            Err(ActionError::new("not supported"))
        );
    }

    #[tokio::test]
    async fn a_shortcut_by_id_runs() {
        let runner = Arc::new(Runner::default());
        let h = handler(runner.clone(), 200);
        assert_eq!(act(&h, "notes").await, Ok(()));
        assert_eq!(*runner.ran.lock().unwrap(), ["notepad"]);
    }

    #[tokio::test]
    async fn an_id_that_is_not_configured_runs_nothing() {
        let runner = Arc::new(Runner::default());
        let h = handler(runner.clone(), 200);
        assert_eq!(
            act(&h, "notepad").await,
            Err(ActionError::new("unknown id"))
        );
        assert!(
            runner.ran.lock().unwrap().is_empty(),
            "the board names ids, never programs"
        );
    }

    #[tokio::test]
    async fn a_failure_is_reported_with_its_reason() {
        let runner = Arc::new(Runner {
            fail: Some(ActionError::new("not found")),
            ..Runner::default()
        });
        assert_eq!(
            act(&handler(runner, 200), "notes").await,
            Err(ActionError::new("not found"))
        );
    }

    #[tokio::test]
    async fn a_second_tap_within_a_second_is_too_soon() {
        let h = handler(Arc::new(Runner::default()), 200);
        assert_eq!(act(&h, "notes").await, Ok(()));
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("too soon")));
        assert_eq!(act(&h, "calc").await, Ok(()), "each control its own gap");
    }

    #[tokio::test]
    async fn a_call_refused_for_a_stuck_worker_does_not_use_up_the_limiter() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let h = handler(runner, 100);
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("timed out")));
        // the worker is stuck: every one of these is refused for that, never as "too soon"
        // (which it would be if the refused first try had been recorded)
        for _ in 0..8 {
            assert_eq!(act(&h, "calc").await, Err(ActionError::new("timed out")));
        }
    }

    #[tokio::test]
    async fn a_quick_second_tap_is_too_soon_even_while_the_first_worker_is_stuck() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let h = handler(runner, 200);
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("timed out")));
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("too soon")));
    }

    #[tokio::test]
    async fn a_launch_that_hangs_times_out_without_blocking_the_caller() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let h = handler(runner, 200);
        let started = Instant::now();
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("timed out")));
        assert!(started.elapsed() < Duration::from_millis(350));
    }

    #[tokio::test]
    async fn a_stuck_launch_blocks_the_next_one_instead_of_piling_up_threads() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let h = handler(runner.clone(), 100);
        assert_eq!(act(&h, "notes").await, Err(ActionError::new("timed out")));
        // the first call is still sleeping in its thread: no second thread is started
        assert_eq!(act(&h, "calc").await, Err(ActionError::new("timed out")));
        // (past the one-second gap between taps of the same control, too)
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(
            *runner.ran.lock().unwrap(),
            ["notepad"],
            "calc never started"
        );
        // the stuck call has ended: a new one is started (and, being slow again, times out)
        assert_eq!(act(&h, "calc").await, Err(ActionError::new("timed out")));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(*runner.ran.lock().unwrap(), ["notepad", "calc"]);
    }
}
