//! The assembly as a whole: the list's order is `hello`'s, every session shares the long-lived
//! parts, and the capabilities are what the code before the integrations announced. Each
//! integration's own rules are tested in its module (`bureau_providers::integration::*`).

use super::*;
use bureau_core::actions::{ActionError, MediaCommand};
use bureau_core::config::parse;
use bureau_core::feed::Outgoing;
use bureau_core::secrets::Token;
use bureau_core::session::BoardHandler;
use bureau_providers::integration::Plumbing;
use bureau_providers::shortcut::ShortcutRunner;
use bureau_providers::shortcut::tests_support::NoopRunner;
use bureau_providers::uptime::{Outcome, State};
use bureau_providers::web::WebError;
use bureau_providers::{MediaProvider, NowPlaying};
use serde_json::json;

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

/// A web that answers nothing.
struct Silent;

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

fn silent() -> Plumbing {
    Ok((
        Arc::new(Silent) as Arc<dyn WebGet>,
        Arc::new(SystemClock::new()) as Arc<dyn Clock>,
    ))
}

/// An assembly over `text` in `dir`: every secret set (or none), doors that answer nothing, a
/// player and a shortcut runner if asked for.
fn assembly(text: &str, dir: &Path, keys: bool, media: bool, runner: bool) -> Assembly {
    with_outside(text, dir, keys, media, runner, |cfg, outside| {
        Assembly::with(None, cfg, outside)
    })
}

/// `f` over `text` and the outside `assembly` describes.
fn with_outside<R>(
    text: &str,
    dir: &Path,
    keys: bool,
    media: bool,
    runner: bool,
    f: impl FnOnce(&Config, &Outside) -> R,
) -> R {
    let cfg = parse(text).unwrap();
    let secret = move |_: &str| Token::new(if keys { "k" } else { "" });
    let outside = Outside {
        dir,
        secret: &secret,
        internet: Internet::offline()
            .with_web(|_| silent())
            .with_calendars(silent)
            .with_probe(|| Ok(Arc::new(Always) as Arc<dyn Probe>)),
        os: Os {
            media: media.then(|| Arc::new(Player) as Arc<dyn MediaProvider>),
            shortcuts: runner.then(|| Arc::new(NoopRunner) as Arc<dyn ShortcutRunner>),
            ..Os::none()
        },
    };
    f(&cfg, &outside)
}

/// What `hello` says (as the reconnect loop puts it together).
fn hello_caps(asm: &Assembly) -> Vec<&'static str> {
    let parts = asm.parts();
    let mut caps = parts.feeds.capabilities();
    caps.extend(parts.extra_caps);
    caps
}

const SHORTCUT: &str = "[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n";
const DESK: &str = "[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n";
const EVERYTHING: &str = "[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n[claude]\nenabled = true\n[github]\nrepos = [\"a/b\"]\n[transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n[transit]\nmetro = true\n[[sites]]\nurl = \"https://example.com\"\n[countdowns]\nurls = [\"https://x/a.ics\"]\n[media]\nlyrics = true\n";

/// The configs of the equivalence table, by name.
const CONFIGS: &[(&str, &str)] = &[
    ("empty", ""),
    ("shortcuts", SHORTCUT),
    ("desk", DESK),
    (
        "by_device",
        "[[lights]]\nid = \"desk\"\nkind = \"govee\"\ndevice = \"AA:BB\"\n",
    ),
    (
        "apple",
        "[[lights]]\nid = \"bed\"\nkind = \"apple\"\nshortcut = \"Bed\"\n",
    ),
    ("claude", "[claude]\nenabled = true\n"),
    (
        "claude_flash",
        "[claude]\nenabled = true\nflash_lights = [\"desk\"]\n[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n",
    ),
    ("github", "[github]\nrepos = [\"a/b\"]\n"),
    (
        "transit_app",
        "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n",
    ),
    ("stm", "[transit]\nmetro = true\n"),
    ("sites", "[[sites]]\nurl = \"https://example.com\"\n"),
    (
        "countdown_dates",
        "[countdowns]\ndays = 2000000\n[[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n",
    ),
    (
        "countdown_url",
        "[countdowns]\nurls = [\"https://x/a.ics\"]\n",
    ),
    ("lyrics", "[media]\nlyrics = true\n"),
    ("everything", EVERYTHING),
];

/// What `hello` said before the integrations (the assembly of 3e8cfde, `with_parts` with the same
/// stand-ins), recorded by running that code: (config, every secret set, a player, a shortcut
/// runner, capabilities).
#[rustfmt::skip]
const BEFORE: &[(&str, bool, bool, bool, &[&str])] = &[
    ("empty", true, false, false, &[]),
    ("empty", true, false, true, &["shortcuts"]),
    ("empty", true, true, false, &["media", "media.art"]),
    ("empty", true, true, true, &["media", "media.art", "shortcuts"]),
    ("empty", false, false, false, &[]),
    ("empty", false, false, true, &["shortcuts"]),
    ("empty", false, true, false, &["media", "media.art"]),
    ("empty", false, true, true, &["media", "media.art", "shortcuts"]),
    ("shortcuts", true, false, false, &[]),
    ("shortcuts", true, false, true, &["shortcuts"]),
    ("shortcuts", true, true, false, &["media", "media.art"]),
    ("shortcuts", true, true, true, &["media", "media.art", "shortcuts"]),
    ("shortcuts", false, false, false, &[]),
    ("shortcuts", false, false, true, &["shortcuts"]),
    ("shortcuts", false, true, false, &["media", "media.art"]),
    ("shortcuts", false, true, true, &["media", "media.art", "shortcuts"]),
    ("desk", true, false, false, &["lights"]),
    ("desk", true, false, true, &["lights", "shortcuts"]),
    ("desk", true, true, false, &["media", "media.art", "lights"]),
    ("desk", true, true, true, &["media", "media.art", "lights", "shortcuts"]),
    ("desk", false, false, false, &["lights"]),
    ("desk", false, false, true, &["lights", "shortcuts"]),
    ("desk", false, true, false, &["media", "media.art", "lights"]),
    ("desk", false, true, true, &["media", "media.art", "lights", "shortcuts"]),
    ("by_device", true, false, false, &["lights"]),
    ("by_device", true, false, true, &["lights", "shortcuts"]),
    ("by_device", true, true, false, &["media", "media.art", "lights"]),
    ("by_device", true, true, true, &["media", "media.art", "lights", "shortcuts"]),
    ("by_device", false, false, false, &["lights"]),
    ("by_device", false, false, true, &["lights", "shortcuts"]),
    ("by_device", false, true, false, &["media", "media.art", "lights"]),
    ("by_device", false, true, true, &["media", "media.art", "lights", "shortcuts"]),
    ("apple", true, false, false, &[]),
    ("apple", true, false, true, &["shortcuts"]),
    ("apple", true, true, false, &["media", "media.art"]),
    ("apple", true, true, true, &["media", "media.art", "shortcuts"]),
    ("apple", false, false, false, &[]),
    ("apple", false, false, true, &["shortcuts"]),
    ("apple", false, true, false, &["media", "media.art"]),
    ("apple", false, true, true, &["media", "media.art", "shortcuts"]),
    ("claude", true, false, false, &["claude"]),
    ("claude", true, false, true, &["claude", "shortcuts"]),
    ("claude", true, true, false, &["media", "media.art", "claude"]),
    ("claude", true, true, true, &["media", "media.art", "claude", "shortcuts"]),
    ("claude", false, false, false, &["claude"]),
    ("claude", false, false, true, &["claude", "shortcuts"]),
    ("claude", false, true, false, &["media", "media.art", "claude"]),
    ("claude", false, true, true, &["media", "media.art", "claude", "shortcuts"]),
    ("claude_flash", true, false, false, &["lights", "claude"]),
    ("claude_flash", true, false, true, &["lights", "claude", "shortcuts"]),
    ("claude_flash", true, true, false, &["media", "media.art", "lights", "claude"]),
    ("claude_flash", true, true, true, &["media", "media.art", "lights", "claude", "shortcuts"]),
    ("claude_flash", false, false, false, &["lights", "claude"]),
    ("claude_flash", false, false, true, &["lights", "claude", "shortcuts"]),
    ("claude_flash", false, true, false, &["media", "media.art", "lights", "claude"]),
    ("claude_flash", false, true, true, &["media", "media.art", "lights", "claude", "shortcuts"]),
    ("github", true, false, false, &["github"]),
    ("github", true, false, true, &["github", "shortcuts"]),
    ("github", true, true, false, &["media", "media.art", "github"]),
    ("github", true, true, true, &["media", "media.art", "github", "shortcuts"]),
    ("github", false, false, false, &[]),
    ("github", false, false, true, &["shortcuts"]),
    ("github", false, true, false, &["media", "media.art"]),
    ("github", false, true, true, &["media", "media.art", "shortcuts"]),
    ("transit_app", true, false, false, &["transit"]),
    ("transit_app", true, false, true, &["transit", "shortcuts"]),
    ("transit_app", true, true, false, &["media", "media.art", "transit"]),
    ("transit_app", true, true, true, &["media", "media.art", "transit", "shortcuts"]),
    ("transit_app", false, false, false, &[]),
    ("transit_app", false, false, true, &["shortcuts"]),
    ("transit_app", false, true, false, &["media", "media.art"]),
    ("transit_app", false, true, true, &["media", "media.art", "shortcuts"]),
    ("stm", true, false, false, &["transit"]),
    ("stm", true, false, true, &["transit", "shortcuts"]),
    ("stm", true, true, false, &["media", "media.art", "transit"]),
    ("stm", true, true, true, &["media", "media.art", "transit", "shortcuts"]),
    ("stm", false, false, false, &[]),
    ("stm", false, false, true, &["shortcuts"]),
    ("stm", false, true, false, &["media", "media.art"]),
    ("stm", false, true, true, &["media", "media.art", "shortcuts"]),
    ("sites", true, false, false, &["uptime"]),
    ("sites", true, false, true, &["uptime", "shortcuts"]),
    ("sites", true, true, false, &["media", "media.art", "uptime"]),
    ("sites", true, true, true, &["media", "media.art", "uptime", "shortcuts"]),
    ("sites", false, false, false, &["uptime"]),
    ("sites", false, false, true, &["uptime", "shortcuts"]),
    ("sites", false, true, false, &["media", "media.art", "uptime"]),
    ("sites", false, true, true, &["media", "media.art", "uptime", "shortcuts"]),
    ("countdown_dates", true, false, false, &["countdowns"]),
    ("countdown_dates", true, false, true, &["countdowns", "shortcuts"]),
    ("countdown_dates", true, true, false, &["media", "media.art", "countdowns"]),
    ("countdown_dates", true, true, true, &["media", "media.art", "countdowns", "shortcuts"]),
    ("countdown_dates", false, false, false, &["countdowns"]),
    ("countdown_dates", false, false, true, &["countdowns", "shortcuts"]),
    ("countdown_dates", false, true, false, &["media", "media.art", "countdowns"]),
    ("countdown_dates", false, true, true, &["media", "media.art", "countdowns", "shortcuts"]),
    ("countdown_url", true, false, false, &["countdowns"]),
    ("countdown_url", true, false, true, &["countdowns", "shortcuts"]),
    ("countdown_url", true, true, false, &["media", "media.art", "countdowns"]),
    ("countdown_url", true, true, true, &["media", "media.art", "countdowns", "shortcuts"]),
    ("countdown_url", false, false, false, &["countdowns"]),
    ("countdown_url", false, false, true, &["countdowns", "shortcuts"]),
    ("countdown_url", false, true, false, &["media", "media.art", "countdowns"]),
    ("countdown_url", false, true, true, &["media", "media.art", "countdowns", "shortcuts"]),
    ("lyrics", true, false, false, &[]),
    ("lyrics", true, false, true, &["shortcuts"]),
    ("lyrics", true, true, false, &["media", "media.art", "media.lyrics"]),
    ("lyrics", true, true, true, &["media", "media.art", "media.lyrics", "shortcuts"]),
    ("lyrics", false, false, false, &[]),
    ("lyrics", false, false, true, &["shortcuts"]),
    ("lyrics", false, true, false, &["media", "media.art", "media.lyrics"]),
    ("lyrics", false, true, true, &["media", "media.art", "media.lyrics", "shortcuts"]),
    ("everything", true, false, false, &["lights", "claude", "transit", "github", "countdowns", "uptime"]),
    ("everything", true, false, true, &["lights", "claude", "transit", "github", "countdowns", "uptime", "shortcuts"]),
    ("everything", true, true, false, &["media", "media.art", "media.lyrics", "lights", "claude", "transit", "github", "countdowns", "uptime"]),
    ("everything", true, true, true, &["media", "media.art", "media.lyrics", "lights", "claude", "transit", "github", "countdowns", "uptime", "shortcuts"]),
    ("everything", false, false, false, &["lights", "claude", "countdowns", "uptime"]),
    ("everything", false, false, true, &["lights", "claude", "countdowns", "uptime", "shortcuts"]),
    ("everything", false, true, false, &["media", "media.art", "media.lyrics", "lights", "claude", "countdowns", "uptime"]),
    ("everything", false, true, true, &["media", "media.art", "media.lyrics", "lights", "claude", "countdowns", "uptime", "shortcuts"]),
];

#[test]
fn hello_announces_what_it_did_before_the_integrations_for_the_same_config() {
    assert_eq!(
        BEFORE.len(),
        CONFIGS.len() * 8,
        "every combination is recorded"
    );
    for (name, keys, media, runner, want) in BEFORE {
        let text = CONFIGS.iter().find(|(n, _)| n == name).unwrap().1;
        let dir = tempfile::tempdir().unwrap();
        let got = hello_caps(&assembly(text, dir.path(), *keys, *media, *runner));
        assert_eq!(
            got, *want,
            "{name} (keys {keys}, media {media}, runner {runner})"
        );
    }
}

async fn reply(handler: &Arc<dyn BoardHandler>, kind: &str, id: &str) -> serde_json::Value {
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let data = json!({"kind": kind, "id": id});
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
async fn two_sessions_share_the_handlers_allowances() {
    let asm = assembly(SHORTCUT, Path::new("."), false, false, true);
    let (first, second) = (asm.parts(), asm.parts());
    assert_eq!(
        reply(&first.extras.handler, "shortcut", "a").await["ok"],
        json!(true)
    );
    // a new session straight after: the same shortcut is still "too soon"
    assert_eq!(
        reply(&second.extras.handler, "shortcut", "a").await["error"],
        json!("too soon")
    );
}

#[tokio::test]
async fn each_action_reaches_its_integrations_handler_and_others_are_not_supported() {
    // lights and Claude, no shortcut runner, no player, no GitHub
    let dir = tempfile::tempdir().unwrap();
    let asm = assembly(
        &format!("{DESK}[claude]\nenabled = true\n"),
        dir.path(),
        false,
        false,
        false,
    );
    let handler = asm.parts().extras.handler;
    let r = reply(&handler, "light", "nope:on").await;
    assert_eq!(
        (r["kind"].clone(), r["error"].clone()),
        (json!("light"), json!("unknown id")),
        "the lights' own refusal"
    );
    assert_eq!(
        reply(&handler, "agent", "show:deadbeef").await["error"],
        json!("unknown id"),
        "Claude's own refusal"
    );
    for (kind, id) in [("shortcut", "a"), ("media", "next"), ("github", "pr:r0:1")] {
        assert_eq!(
            reply(&handler, kind, id).await["error"],
            json!("not supported"),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn the_board_reports_its_diag_for_board_info() {
    let dir = tempfile::tempdir().unwrap();
    let asm = assembly("", dir.path(), false, false, false);
    let (tx, _rx) = tokio::sync::mpsc::channel(2);
    let data = json!({"firmware": "0.3.17", "reset_reason": "power-on", "rssi": -61, "junk": 1});
    asm.parts().extras.handler.handle(
        bureau_core::protocol::Message::new("diag", data.as_object().unwrap().clone()),
        tx,
    );
    // Written on a blocking thread, not by the session's task: waited for.
    let path = bureau_core::board_info::diag_path(dir.path());
    let mut saved = None;
    for _ in 0..500 {
        saved = std::fs::read_to_string(&path).ok().and_then(|t| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&t).ok()
        });
        if saved.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let saved = saved.expect("board-diag.json written");
    assert_eq!(saved["firmware"], json!("0.3.17"));
    assert_eq!(saved["rssi"], json!(-61));
    assert!(saved.contains_key("received_at"));
    assert!(
        !saved.contains_key("junk"),
        "only the known fields are kept"
    );
}

#[test]
fn every_session_gets_the_same_log_budgets_and_the_one_router() {
    let asm = assembly(SHORTCUT, Path::new("."), false, false, true);
    let before = Arc::strong_count(&asm.router);
    let (first, second) = (asm.parts(), asm.parts());
    assert!(Arc::ptr_eq(
        &first.extras.bad_messages,
        &second.extras.bad_messages
    ));
    assert!(Arc::ptr_eq(&first.extras.bad_messages, &asm.bad_messages));
    assert_eq!(
        Arc::strong_count(&asm.router),
        before + 2,
        "each handler holds the same one"
    );
}

#[test]
fn the_shortcuts_config_goes_first_and_the_status_page_gets_the_lights() {
    let asm = assembly(
        &format!("{SHORTCUT}{DESK}"),
        Path::new("."),
        false,
        false,
        true,
    );
    assert!(asm.lights().is_some_and(|l| l.knows("desk")));
    let config = asm.parts().extras.config.expect("the shortcuts' config");
    assert_eq!(config.data["shortcuts"][0]["id"], json!("a"));
    // no runner: no shortcuts integration, so no config; no lights either
    let without = assembly(SHORTCUT, Path::new("."), false, false, false);
    assert!(without.lights().is_none());
    assert!(without.parts().extras.config.is_none());
    assert_eq!(hello_caps(&without), Vec::<&str>::new());
}

/// The assembly's reports are the integrations' own `report`s (what `bureau doctor` prints), in
/// `hello`'s order, one per kind whether or not it is on; an integration is in exactly when its
/// report says on.
#[test]
fn the_assembly_reports_what_the_dry_reports_say_for_every_config() {
    for (name, text) in CONFIGS {
        for (keys, media, runner) in [
            (true, true, true),
            (false, false, false),
            (true, false, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (opened, dry, count) =
                with_outside(text, dir.path(), keys, media, runner, |cfg, o| {
                    let asm = Assembly::with(None, cfg, o);
                    (
                        asm.reports().to_vec(),
                        reports(cfg, o),
                        asm.integrations.len(),
                    )
                });
            assert_eq!(
                opened, dry,
                "{name} (keys {keys}, media {media}, runner {runner})"
            );
            let names: Vec<_> = opened.iter().map(|r| r.name).collect();
            assert_eq!(
                names,
                [
                    "Media",
                    "Lights",
                    "Claude",
                    "Transit",
                    "GitHub",
                    "Countdowns",
                    "Uptime",
                    "Internet",
                    "Shortcuts",
                    "Monitor"
                ]
            );
            assert_eq!(opened.iter().filter(|r| r.is_on()).count(), count, "{name}");
        }
    }
}
