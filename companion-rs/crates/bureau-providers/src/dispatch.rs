//! Carrying out what the board asked for, and the answer it gets back (app.py `_act`).

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{
    ActionError, ActionKind, ActionRequest, MediaAction, RateLimiter, action_result, check_media,
    parse_media_id,
};
use bureau_core::claude::is_session_id;
use bureau_core::claude_tracker::Claude;
use bureau_core::feed::Refresher;
use bureau_core::protocol::Message;
use bureau_core::shortcuts::Shortcut;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use governor::{DefaultDirectRateLimiter, DefaultKeyedRateLimiter, Quota};

use crate::github::Github;
use crate::lights::Lights;
use crate::media::{MediaProvider, MediaState};
use crate::shortcut::ShortcutRunner;

pub const ACTION_TIMEOUT: Duration = Duration::from_secs(10);

/// Taps per light: this many in a burst, then this many a second. The firmware sends a
/// brightness only when the slider is released, so a person never meets it.
const LIGHT_BURST: u32 = 5;
const LIGHT_PER_SECOND: u32 = 10;

/// A light's allowance of taps (governor's GCRA, one cell per light id).
fn light_quota() -> Quota {
    Quota::per_second(NonZeroU32::new(LIGHT_PER_SECOND).unwrap())
        .allow_burst(NonZeroU32::new(LIGHT_BURST).unwrap())
}

/// One blocking worker at a time for a kind of action, like the feeds' pollers: a call that
/// hangs is given up on (the board hears "timed out") but its thread cannot be stopped, so
/// the next call of that kind is refused until it ends, instead of leaving one more thread
/// stuck for every tap.
#[derive(Clone, Default)]
struct Gate(Arc<AtomicBool>);

struct Permit(Arc<AtomicBool>);

impl Gate {
    fn enter(&self) -> Option<Permit> {
        (!self.0.swap(true, Ordering::AcqRel)).then(|| Permit(self.0.clone()))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Dispatcher {
    shortcuts: Vec<Shortcut>,
    runner: Arc<dyn ShortcutRunner>,
    media: Option<Arc<dyn MediaProvider>>,
    media_state: MediaState,
    /// Per session (the feeds are rebuilt for each one); everything else here lives as long as
    /// the process, so a board that reconnects does not get fresh allowances.
    media_refresh: Mutex<Option<Refresher>>,
    lights: Option<Arc<Lights>>,
    lights_refresh: Mutex<Option<Refresher>>,
    /// The Claude tracker "Show on PC" looks sessions up in; None: no session is known.
    claude: Option<Arc<Claude>>,
    /// When a session's window was last asked for (one a second, whoever asks).
    agent_gap: DefaultDirectRateLimiter,
    /// The GitHub source a `github` action looks pull requests up in; None: none is known.
    github: Option<Arc<Github>>,
    /// One pull request opened a second, whoever asks.
    github_gap: DefaultDirectRateLimiter,
    github_gate: Gate,
    limiter: Mutex<RateLimiter>,
    timeout: Duration,
    shortcut_gate: Gate,
    media_gate: Gate,
    /// One per configured entry (light or group) and one for layout changes (`hide`/`show`), so
    /// a slow light (a Bluetooth tap takes seconds) never makes another one time out. A group's
    /// fan-out to its members runs inside the group's worker and takes no other gate: a member
    /// is never an entry of its own, so there is nothing to wait on and no deadlock.
    layout_gate: Gate,
    unknown_light_gate: Gate,
    lights_gates: Mutex<std::collections::HashMap<String, Gate>>,
    agent_gate: Gate,
    /// One per configured light (an id the board makes up gets none).
    light_taps: DefaultKeyedRateLimiter<String>,
    warnings: WarnBudget,
}

/// For a computer with lights but no shortcut runner: every shortcut is "not supported".
struct NoShortcuts;

impl ShortcutRunner for NoShortcuts {
    fn capabilities(&self) -> Vec<&'static str> {
        Vec::new()
    }
    fn vk_for_char(&self, _c: char) -> Option<u8> {
        None
    }
    fn send_keys(&self, _vks: &[u8]) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    fn open_url(&self, _url: &str) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    fn open_app(&self, _app: &str) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    fn run_command(&self, _line: &str) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    fn lock(&self) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
}

impl Dispatcher {
    /// No shortcut runner and no media on this OS: those answer "not supported".
    pub fn without_shortcuts() -> Self {
        Self::new(
            Vec::new(),
            Arc::new(NoShortcuts),
            None,
            MediaState::default(),
            None,
        )
    }

    /// Only lights (no shortcut runner on this OS): shortcuts and media answer "not supported".
    pub fn for_lights(lights: Arc<Lights>) -> Self {
        Self::without_shortcuts().with_lights(lights)
    }

    /// The source whose pull requests a `github` action may name.
    pub fn with_github(mut self, github: Arc<Github>) -> Self {
        self.github = Some(github);
        self
    }

    /// The tracker whose sessions an `agent` action may name.
    pub fn with_claude(mut self, claude: Arc<Claude>) -> Self {
        self.claude = Some(claude);
        self
    }

    pub fn new(
        shortcuts: Vec<Shortcut>,
        runner: Arc<dyn ShortcutRunner>,
        media: Option<Arc<dyn MediaProvider>>,
        media_state: MediaState,
        media_refresh: Option<Refresher>,
    ) -> Self {
        Self {
            shortcuts,
            runner,
            media,
            media_state,
            media_refresh: Mutex::new(media_refresh),
            lights: None,
            lights_refresh: Mutex::new(None),
            claude: None,
            agent_gap: DefaultDirectRateLimiter::direct(
                Quota::with_period(bureau_core::actions::SHORTCUT_GAP).unwrap(),
            ),
            github: None,
            github_gap: DefaultDirectRateLimiter::direct(
                Quota::with_period(bureau_core::actions::SHORTCUT_GAP).unwrap(),
            ),
            github_gate: Gate::default(),
            limiter: Mutex::new(RateLimiter::default()),
            timeout: ACTION_TIMEOUT,
            shortcut_gate: Gate::default(),
            media_gate: Gate::default(),
            layout_gate: Gate::default(),
            unknown_light_gate: Gate::default(),
            lights_gates: Mutex::new(std::collections::HashMap::new()),
            agent_gate: Gate::default(),
            light_taps: DefaultKeyedRateLimiter::keyed(light_quota()),
            warnings: WarnBudget::default(),
        }
    }

    /// The current session's media refresher (None between sessions).
    pub fn set_refresher(&self, refresh: Option<Refresher>) {
        *self.media_refresh.lock().unwrap_or_else(|e| e.into_inner()) = refresh;
    }

    /// The lights a `light` action may name. Without them such an action is "not supported".
    pub fn with_lights(mut self, lights: Arc<Lights>) -> Self {
        self.lights = Some(lights);
        self
    }

    /// The current session's lights refresher (None between sessions).
    pub fn set_lights_refresher(&self, refresh: Option<Refresher>) {
        *self
            .lights_refresh
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = refresh;
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The `action_result` to send (None for an id the board never sends).
    pub async fn handle(&self, req: ActionRequest) -> Option<Message> {
        let outcome = self.act(&req).await;
        if let Err(e) = &outcome {
            self.warnings.warn(format_args!(
                "{} action {} failed: {}",
                req.kind.as_str(),
                printable(&req.id, 32),
                e
            ));
        }
        action_result(&req, outcome)
    }

    async fn act(&self, req: &ActionRequest) -> Result<(), ActionError> {
        match req.kind {
            ActionKind::Media => self.media(&req.id).await,
            ActionKind::Shortcut => self.shortcut(&req.id).await,
            ActionKind::Light => self.light(&req.id).await,
            ActionKind::Agent => self.agent(&req.id).await,
            ActionKind::Github => self.github(&req.id).await,
        }
    }

    /// `pr:<id>`: opens that pull request in the browser. Only the id comes from the board; the
    /// URL is the one the GitHub source built for it from the configured repository and the
    /// pull request's number, so an id the last message did not list is refused ("unknown id")
    /// and nothing the board sent is ever opened.
    async fn github(&self, id: &str) -> Result<(), ActionError> {
        let Some(pr) = id.strip_prefix("pr:") else {
            self.warnings
                .warn(format_args!("unknown github action {}", printable(id, 32)));
            return Err(ActionError::new("unknown id"));
        };
        let source = self.github.clone().ok_or(ActionError::new("unknown id"))?;
        let url = source.pr_url(pr).ok_or_else(|| {
            self.warnings.warn(format_args!(
                "board asked for unknown pull request {}",
                printable(pr, 32)
            ));
            ActionError::new("unknown id")
        })?;
        if !url.starts_with("https://github.com/") || crate::shortcut::check_url(&url).is_err() {
            return Err(ActionError::new("failed"));
        }
        if self.github_gap.check().is_err() {
            return Err(ActionError::new("too soon"));
        }
        let permit = self.enter(&self.github_gate)?;
        let runner = self.runner.clone();
        self.blocking(permit, move || runner.open_url(&url)).await
    }

    /// Runs blocking OS work on its own thread, with a time limit; the thread is left to finish.
    /// The permit comes from `enter`, taken before anything is recorded against the caller.
    async fn blocking<T: Send + 'static>(
        &self,
        permit: Permit,
        work: impl FnOnce() -> Result<T, ActionError> + Send + 'static,
    ) -> Result<T, ActionError> {
        let work = move || {
            let _permit = permit; // freed when the work really ends, not when we stop waiting
            work()
        };
        match tokio::time::timeout(self.timeout, tokio::task::spawn_blocking(work)).await {
            Err(_) => Err(ActionError::new("timed out")),
            Ok(Err(_)) => Err(ActionError::new("failed")), // the work panicked
            Ok(Ok(result)) => result,
        }
    }

    /// While an earlier call of the same `gate` is still stuck, nothing new is started.
    fn enter(&self, gate: &Gate) -> Result<Permit, ActionError> {
        gate.enter().ok_or_else(|| {
            self.warnings.warn(format_args!(
                "an earlier action is still running: not starting another"
            ));
            ActionError::new("timed out")
        })
    }

    async fn shortcut(&self, id: &str) -> Result<(), ActionError> {
        let found = self.shortcuts.iter().find(|s| s.id == id).cloned();
        let shortcut = found.ok_or_else(|| {
            self.warnings.warn(format_args!(
                "board asked for unknown shortcut {}",
                printable(id, 32)
            ));
            ActionError::new("unknown id")
        })?;
        // Under one lock, with nothing awaited: ask the limiter first (a quick second tap is
        // "too soon", as PROTOCOL.md says, even while the first worker still holds the gate),
        // then the gate (a call refused for a stuck worker must not use up the burst), and only
        // then record the launch.
        let permit = {
            let mut limiter = self
                .limiter
                .lock()
                .map_err(|_| ActionError::new("failed"))?;
            let now = Instant::now();
            limiter.peek(("shortcut", id), now)?;
            let permit = self.enter(&self.shortcut_gate)?;
            limiter.record(("shortcut", id), now);
            permit
        };
        let runner = self.runner.clone();
        self.blocking(permit, move || runner.run(&shortcut)).await
    }

    /// `<light id>:<verb>`. Only the light's id is looked up, in the configured lights. Each
    /// light has a token bucket (a burst of 5, then 10 a second): a flood of taps is "too soon"
    /// instead of a flood of packets on the home network. The gate keeps a light that hangs
    /// from piling up workers. A group's id is one tap here but fans out to up to 8 members, so
    /// it multiplies the packets per tap by that. `hide`/`show` also have their own allowance
    /// for writes that happen (`Lights::set_hidden`).
    async fn light(&self, id: &str) -> Result<(), ActionError> {
        let lights = self
            .lights
            .clone()
            .ok_or(ActionError::new("not supported"))?;
        let light_id = id.split_once(':').map_or(id, |(light, _)| light);
        let configured = lights.knows(light_id);
        // Refused for lack of a token before the gate is asked (governor only consumes, so a tap
        // the gate then refuses has spent one: only while a worker is stuck, and a token is a
        // tenth of a second). A made-up id is never given a bucket.
        if configured && self.light_taps.check_key(&light_id.to_string()).is_err() {
            self.warnings.warn(format_args!(
                "too many taps for light {}",
                printable(light_id, 32)
            ));
            return Err(ActionError::new("too soon"));
        }
        let verb = id.split_once(':').map_or("", |(_, v)| v);
        let gate = if matches!(verb, "hide" | "show") {
            // Layout writes keep their own lane.
            self.layout_gate.clone()
        } else if configured {
            self.lights_gates
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(light_id.to_string())
                .or_default()
                .clone()
        } else {
            // An id nobody configured is refused at once; it gets no entry of its own.
            self.unknown_light_gate.clone()
        };
        let permit = self.enter(&gate)?;
        let action = id.to_string();
        let result = self.blocking(permit, move || lights.handle(&action)).await;
        let refresh = self
            .lights_refresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(refresh) = refresh {
            refresh.refresh(); // send the new state straight away, even after a failure
        }
        result
    }

    /// `show:<8 hex>`: brings that agent session's terminal window to the front. Only the
    /// session's id comes from the board: the tracker looks it up in what its own hooks
    /// recorded, so an id it doesn't know is refused and the window is found from process ids
    /// the hook wrote, never from anything the board sent.
    async fn agent(&self, id: &str) -> Result<(), ActionError> {
        let (verb, sid) = id.split_once(':').unwrap_or((id, ""));
        if verb != "show" || !is_session_id(sid) {
            // only `show:<8 hex>` is a thing
            self.warnings
                .warn(format_args!("unknown agent action {}", printable(id, 32)));
            return Err(ActionError::new("unknown id"));
        }
        if self.agent_gap.check().is_err() {
            return Err(ActionError::new("too soon"));
        }
        let claude = self.claude.clone().ok_or(ActionError::new("unknown id"))?;
        let permit = self.enter(&self.agent_gate)?;
        let sid = sid.to_string();
        self.blocking(permit, move || claude.show(&sid)).await
    }

    async fn media(&self, id: &str) -> Result<(), ActionError> {
        let action = parse_media_id(id)?;
        let provider = self
            .media
            .clone()
            .ok_or(ActionError::new("not supported"))?;
        check_media(action, &self.media_state.snapshot())?;
        let permit = self.enter(&self.media_gate)?;
        let result = self
            .blocking(permit, move || match action {
                MediaAction::Control(c) => provider.control(c),
                MediaAction::Seek(to) => provider.seek(to),
                MediaAction::Volume(p) => provider.set_volume(p),
            })
            .await;
        let refresh = self
            .media_refresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(refresh) = refresh {
            refresh.refresh(); // the board should see the change now, not at the next heartbeat
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{MediaProvider, NowPlaying};
    use bureau_core::actions::MediaCommand;
    use bureau_core::shortcuts::ShortcutKind;
    use serde_json::json;
    use std::sync::Mutex;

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

    #[derive(Default)]
    struct Player {
        calls: Mutex<Vec<String>>,
    }
    impl MediaProvider for Player {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["media"]
        }
        fn now_playing(&self) -> NowPlaying {
            NowPlaying::default()
        }
        fn control(&self, c: MediaCommand) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("{c:?}"));
            Ok(())
        }
        fn seek(&self, s: u32) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("seek {s}"));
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

    fn dispatcher(runner: Runner, player: Option<Arc<Player>>, state: MediaState) -> Dispatcher {
        let media = player.map(|p| p as Arc<dyn MediaProvider>);
        Dispatcher::new(
            vec![app("notes", "notepad"), app("calc", "calc")],
            Arc::new(runner),
            media,
            state,
            None,
        )
        .with_timeout(Duration::from_millis(200))
    }

    fn req(kind: ActionKind, id: &str) -> ActionRequest {
        ActionRequest {
            kind,
            id: id.into(),
        }
    }

    fn result(m: Option<Message>) -> serde_json::Value {
        serde_json::Value::Object(m.expect("a result").data)
    }

    #[tokio::test]
    async fn a_shortcut_by_id_runs_and_says_started() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r, json!({"id": "notes", "kind": "shortcut", "ok": true}));
    }

    #[tokio::test]
    async fn an_id_that_is_not_configured_runs_nothing() {
        let runner = Arc::new(Runner::default());
        let d = Dispatcher::new(
            vec![app("notes", "notepad")],
            runner.clone(),
            None,
            MediaState::default(),
            None,
        );
        let r = result(d.handle(req(ActionKind::Shortcut, "notepad")).await);
        assert_eq!(r["ok"], json!(false));
        assert_eq!(r["error"], json!("unknown id"));
        assert!(
            runner.ran.lock().unwrap().is_empty(),
            "the board names ids, never programs"
        );
    }

    #[tokio::test]
    async fn a_failure_is_reported_with_its_reason_not_its_text() {
        let runner = Runner {
            fail: Some(ActionError::new("not found")),
            ..Runner::default()
        };
        let d = dispatcher(runner, None, MediaState::default());
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(
            (r["ok"].clone(), r["error"].clone()),
            (json!(false), json!("not found"))
        );
    }

    #[tokio::test]
    async fn a_second_tap_within_a_second_is_too_soon() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        assert_eq!(
            result(d.handle(req(ActionKind::Shortcut, "notes")).await)["ok"],
            json!(true)
        );
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r["error"], json!("too soon"));
        assert_eq!(
            result(d.handle(req(ActionKind::Shortcut, "calc")).await)["ok"],
            json!(true)
        );
    }

    #[tokio::test]
    async fn a_call_refused_for_a_stuck_worker_does_not_use_up_the_limiter() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let d = Dispatcher::new(
            vec![app("notes", "notepad"), app("calc", "calc")],
            runner,
            None,
            MediaState::default(),
            None,
        )
        .with_timeout(Duration::from_millis(100));
        assert_eq!(
            result(d.handle(req(ActionKind::Shortcut, "notes")).await)["error"],
            json!("timed out")
        );
        // the worker is stuck: every one of these is refused for that, never as "too soon"
        // (which it would be if the refused first try had been recorded)
        for _ in 0..8 {
            assert_eq!(
                result(d.handle(req(ActionKind::Shortcut, "calc")).await)["error"],
                json!("timed out")
            );
        }
    }

    #[tokio::test]
    async fn a_quick_second_tap_is_too_soon_even_while_the_first_worker_is_stuck() {
        let runner = Runner {
            slow: true,
            ..Runner::default()
        };
        let d = dispatcher(runner, None, MediaState::default());
        assert_eq!(
            result(d.handle(req(ActionKind::Shortcut, "notes")).await)["error"],
            json!("timed out")
        );
        // the first worker still holds the gate, but this is the same control within a second
        assert_eq!(
            result(d.handle(req(ActionKind::Shortcut, "notes")).await)["error"],
            json!("too soon")
        );
    }

    #[tokio::test]
    async fn a_launch_that_hangs_times_out_without_blocking_the_caller() {
        let runner = Runner {
            slow: true,
            ..Runner::default()
        };
        let d = dispatcher(runner, None, MediaState::default());
        let started = std::time::Instant::now();
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r["error"], json!("timed out"));
        assert!(started.elapsed() < Duration::from_millis(350));
    }

    #[tokio::test]
    async fn a_stuck_launch_blocks_the_next_one_instead_of_piling_up_threads() {
        let runner = Arc::new(Runner {
            slow: true,
            ..Runner::default()
        });
        let d = Dispatcher::new(
            vec![app("notes", "notepad"), app("calc", "calc")],
            runner.clone(),
            None,
            MediaState::default(),
            None,
        )
        .with_timeout(Duration::from_millis(100));
        let first = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(first["error"], json!("timed out"));
        // the first call is still sleeping in its thread: no second thread is started
        let second = result(d.handle(req(ActionKind::Shortcut, "calc")).await);
        assert_eq!(second["error"], json!("timed out"));
        // (past the one-second gap between taps of the same control, too)
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(
            runner.ran.lock().unwrap().as_slice(),
            ["notepad"],
            "calc never started"
        );
        // the stuck call has ended: a new one is started (and, being slow again, times out)
        let third = result(d.handle(req(ActionKind::Shortcut, "calc")).await);
        assert_eq!(third["error"], json!("timed out"));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(runner.ran.lock().unwrap().as_slice(), ["notepad", "calc"]);
    }

    #[tokio::test]
    async fn media_controls_reach_the_player() {
        let player = Arc::new(Player::default());
        let d = dispatcher(
            Runner::default(),
            Some(player.clone()),
            MediaState::default(),
        );
        assert_eq!(
            result(d.handle(req(ActionKind::Media, "next")).await)["ok"],
            json!(true)
        );
        assert_eq!(player.calls.lock().unwrap().as_slice(), ["Next"]);
    }

    #[tokio::test]
    async fn a_seek_is_checked_against_the_last_media_message() {
        let player = Arc::new(Player::default());
        let state = MediaState::default();
        let d = dispatcher(Runner::default(), Some(player.clone()), state.clone());
        assert_eq!(
            result(d.handle(req(ActionKind::Media, "seek:30")).await)["error"],
            json!("not supported")
        );
        state.set_for_test(json!({"duration_s": 100, "can_seek": true}));
        assert_eq!(
            result(d.handle(req(ActionKind::Media, "seek:101")).await)["error"],
            json!("out of range")
        );
        assert_eq!(
            result(d.handle(req(ActionKind::Media, "seek:30")).await)["ok"],
            json!(true)
        );
        assert_eq!(player.calls.lock().unwrap().as_slice(), ["seek 30"]);
    }

    #[tokio::test]
    async fn media_with_no_provider_is_not_supported() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        assert_eq!(
            result(d.handle(req(ActionKind::Media, "next")).await)["error"],
            json!("not supported")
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
    fn with_agent(focus: Arc<Windows>) -> Dispatcher {
        use bureau_core::claude::Event;
        let cfg = bureau_core::claude_tracker::ClaudeConfig::new(".".into());
        let claude = Arc::new(Claude::new(cfg, focus));
        claude.lock().apply(&Event {
            ts: 1.0,
            event: "Stop".into(),
            session: Some("1e98f4c7".into()),
            pids: Some(vec![77]),
            ..Event::default()
        });
        dispatcher(Runner::default(), None, MediaState::default()).with_claude(claude)
    }

    #[tokio::test]
    async fn show_raises_the_window_of_a_session_the_tracker_knows() {
        let focus = Arc::new(Windows::default());
        let d = with_agent(focus.clone());
        let r = result(d.handle(req(ActionKind::Agent, "show:1e98f4c7")).await);
        assert_eq!(
            (r["kind"].clone(), r["ok"].clone()),
            (json!("agent"), json!(true))
        );
        assert_eq!(*focus.shown.lock().unwrap(), [vec![77]]);
    }

    #[tokio::test]
    async fn show_refuses_malformed_and_unknown_ids_before_touching_a_window() {
        let focus = Arc::new(Windows::default());
        let d = with_agent(focus.clone());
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
                result(d.handle(req(ActionKind::Agent, bad)).await)["error"],
                json!("unknown id"),
                "{bad:?}"
            );
        }
        // well formed, but nobody's session
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(
            result(d.handle(req(ActionKind::Agent, "show:deadbeef")).await)["error"],
            json!("unknown id")
        );
        assert!(focus.shown.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn show_is_at_most_once_a_second_and_says_why_it_failed() {
        let focus = Arc::new(Windows {
            result: Some(ActionError::new("not found")),
            ..Windows::default()
        });
        let d = with_agent(focus.clone());
        assert_eq!(
            result(d.handle(req(ActionKind::Agent, "show:1e98f4c7")).await)["error"],
            json!("not found")
        );
        assert_eq!(
            result(d.handle(req(ActionKind::Agent, "show:1e98f4c7")).await)["error"],
            json!("too soon")
        );
        assert_eq!(focus.shown.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn without_a_tracker_no_session_is_known() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        assert_eq!(
            result(d.handle(req(ActionKind::Agent, "show:abcd1234")).await)["error"],
            json!("unknown id")
        );
    }

    /// A kind of light that records what it was asked, and can be slow.
    #[derive(Default)]
    struct Bulb {
        taps: Mutex<Vec<String>>,
        slow: bool,
        /// Only this light is slow.
        slow_id: Option<&'static str>,
    }
    impl crate::lights::LightKind for Bulb {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(
            &self,
            _c: &bureau_core::lights::LightConfig,
            _now: Instant,
        ) -> serde_json::Map<String, serde_json::Value> {
            serde_json::Map::new()
        }
        fn tap(
            &self,
            c: &bureau_core::lights::LightConfig,
            req: &bureau_core::lights::Request,
        ) -> Result<(), ActionError> {
            if self.slow || self.slow_id == Some(c.id.as_str()) {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.taps
                .lock()
                .unwrap()
                .push(format!("{} {:?}", c.id, req.tap));
            Ok(())
        }
    }

    fn with_bulb(bulb: Arc<Bulb>) -> Dispatcher {
        let config = bureau_core::lights::LightConfig {
            id: "desk".into(),
            name: "Desk".into(),
            kind: "govee".into(),
            ..Default::default()
        };
        let lights = Lights::new(vec![config], vec![bulb]);
        dispatcher(Runner::default(), None, MediaState::default()).with_lights(Arc::new(lights))
    }

    #[tokio::test]
    async fn a_light_by_id_is_switched_and_says_done() {
        let bulb = Arc::new(Bulb::default());
        let d = with_bulb(bulb.clone());
        let r = result(d.handle(req(ActionKind::Light, "desk:on")).await);
        assert_eq!(r, json!({"id": "desk:on", "kind": "light", "ok": true}));
        assert_eq!(*bulb.taps.lock().unwrap(), ["desk Some(On)"]);
    }

    #[tokio::test]
    async fn only_a_configured_light_id_is_acted_on() {
        let bulb = Arc::new(Bulb::default());
        let d = with_bulb(bulb.clone());
        for id in ["nope:on", "desk2:on", "../desk:on", ""] {
            let r = result(d.handle(req(ActionKind::Light, id)).await);
            assert_eq!(
                (r["ok"].clone(), r["error"].clone()),
                (json!(false), json!("unknown id")),
                "{id:?}"
            );
        }
        let r = result(d.handle(req(ActionKind::Light, "desk:dance")).await);
        assert_eq!(r["error"], json!("failed"));
        assert!(bulb.taps.lock().unwrap().is_empty());
    }

    #[test]
    fn a_light_holds_a_burst_and_refills_ten_a_second() {
        let clock = governor::clock::FakeRelativeClock::default();
        let taps = governor::RateLimiter::hashmap_with_clock(light_quota(), clock.clone());
        let tap = || taps.check_key(&"desk").is_ok();
        for _ in 0..5 {
            assert!(tap());
        }
        assert!(!tap(), "burst spent");
        clock.advance(Duration::from_millis(50));
        assert!(!tap(), "half a token");
        clock.advance(Duration::from_millis(50));
        assert!(tap(), "one token after 100 ms");
        assert!(!tap());
        clock.advance(Duration::from_secs(60));
        let n = (0..20).filter(|_| tap()).count();
        assert_eq!(n, 5, "never more than the burst");
        assert!(taps.check_key(&"other").is_ok(), "each light has its own");
    }

    #[tokio::test]
    async fn a_flood_of_taps_on_one_light_is_too_soon() {
        let bulb = Arc::new(Bulb::default());
        let d = with_bulb(bulb.clone());
        let mut errors = Vec::new();
        for _ in 0..30 {
            let r = result(d.handle(req(ActionKind::Light, "desk:bri:50")).await);
            errors.push(r["error"].clone());
        }
        assert!(errors[..5].iter().all(|e| e.is_null()), "{errors:?}");
        assert!(errors.contains(&json!("too soon")), "{errors:?}");
        assert!(bulb.taps.lock().unwrap().len() < 30);
        // Made-up ids are "unknown id", never "too soon", and get no bucket.
        for n in 0..30 {
            let r = result(d.handle(req(ActionKind::Light, &format!("x{n}:on"))).await);
            assert_eq!(r["error"], json!("unknown id"));
        }
        assert_eq!(d.light_taps.len(), 1);
    }

    #[tokio::test]
    async fn with_no_lights_configured_a_light_action_is_not_supported() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        let r = result(d.handle(req(ActionKind::Light, "desk:on")).await);
        assert_eq!(r["error"], json!("not supported"));
    }

    #[tokio::test]
    async fn a_light_that_hangs_costs_one_worker_not_one_per_tap() {
        let bulb = Arc::new(Bulb {
            slow: true,
            ..Bulb::default()
        });
        let d = with_bulb(bulb.clone());
        let first = result(d.handle(req(ActionKind::Light, "desk:on")).await);
        assert_eq!(first["error"], json!("timed out"));
        // The first worker is still asleep: the next tap is refused, nothing new is started.
        let second = result(d.handle(req(ActionKind::Light, "desk:off")).await);
        assert_eq!(second["error"], json!("timed out"));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(bulb.taps.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_slow_light_does_not_make_another_light_or_a_layout_change_time_out() {
        let bulb = Arc::new(Bulb {
            slow_id: Some("strip"),
            ..Bulb::default()
        });
        let cfg = |id: &str| bureau_core::lights::LightConfig {
            id: id.into(),
            name: id.into(),
            kind: "govee".into(),
            ..Default::default()
        };
        let lights = Lights::new(vec![cfg("strip"), cfg("desk")], vec![bulb.clone()]);
        let d = Arc::new(
            dispatcher(Runner::default(), None, MediaState::default())
                .with_lights(Arc::new(lights)),
        );
        let slow = {
            let d = d.clone();
            tokio::spawn(async move { d.handle(req(ActionKind::Light, "strip:on")).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let desk = result(d.handle(req(ActionKind::Light, "desk:on")).await);
        assert_eq!(desk["ok"], json!(true), "{desk}");
        // a layout change has its own lane (it is refused for its own reasons, not as stuck)
        let hide = result(d.handle(req(ActionKind::Light, "desk:hide")).await);
        assert_ne!(hide["error"], json!("timed out"), "{hide}");
        // the same light is still held by its own worker
        let again = result(d.handle(req(ActionKind::Light, "strip:off")).await);
        assert_eq!(again["error"], json!("timed out"));
        let _ = slow.await;
    }
}
