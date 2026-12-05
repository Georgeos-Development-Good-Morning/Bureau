//! A tap on the board over a real session, through the integrations and the router as the
//! assembly wires them: config first, then the action's answer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::config::parse;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::FeedSet;
use bureau_core::protocol::Message;
use bureau_core::session::{self, End, Extras};
use bureau_providers::dispatch::Router;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::integration::media::MediaIntegration;
use bureau_providers::integration::shortcuts::ShortcutsIntegration;
use bureau_providers::integration::{Integration, Internet, Os, Outside};
use bureau_providers::media::{MediaProvider, NowPlaying};
use bureau_providers::shortcut::ShortcutRunner;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::duplex;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::protocol::Role;

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);
impl ShortcutRunner for Recorder {
    fn vk_for_char(&self, _c: char) -> Option<u8> {
        None
    }
    fn send_keys(&self, _v: &[u8]) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn open_url(&self, _u: &str) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn open_app(&self, a: &str) -> Result<(), bureau_core::actions::ActionError> {
        self.0.lock().unwrap().push(a.into());
        Ok(())
    }
    fn run_command(&self, _l: &str) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn lock(&self) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
}

struct Player;
impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            playing: true,
            title: Some("S".into()),
            ..NowPlaying::default()
        }
    }
    fn control(
        &self,
        _c: bureau_core::actions::MediaCommand,
    ) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_tap_runs_the_configured_shortcut_and_is_answered() {
    let cfg = parse(
        "[[shortcuts]]\nid = \"notes\"\nlabel = \"Notes\"\nkind = \"app\"\ntarget = \"notepad\"\n",
    )
    .unwrap();
    let runner = Arc::new(Recorder::default());
    let player: Arc<dyn MediaProvider> = Arc::new(Player);
    let signal = CoverSignal::new();
    // The two integrations the assembly would make on an OS with a runner and a player.
    let outside = Outside {
        dir: std::path::Path::new("."),
        secret: &|_| bureau_core::secrets::Token::new(""),
        internet: Internet::offline(),
        os: Os {
            media: Some(player),
            shortcuts: Some(runner.clone()),
            ..Os::none()
        },
    };
    let shortcuts = ShortcutsIntegration::open(&cfg, &outside).1.unwrap();
    let media = MediaIntegration::open(&cfg, &outside, signal.clone())
        .1
        .unwrap();
    let list: [&dyn Integration; 2] = [&media, &shortcuts];
    let feeds = FeedSet::with_refreshers(list.iter().flat_map(|i| i.feeds()).collect());
    let config = shortcuts.config();
    let router = Router::new(list.iter().filter_map(|i| i.handler()).collect());
    let handler = CompanionHandler::new(signal).with_router(Arc::new(router));

    let (a, b) = duplex(1 << 20);
    let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
    let mut board = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
    let board_task = tokio::spawn(async move {
        board.next().await.unwrap().unwrap(); // hello
        board
            .send(Ws::text(
                json!({"v":1,"type":"welcome","data":{"firmware":"t"}}).to_string(),
            ))
            .await
            .unwrap();
        let first =
            Message::decode(board.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(first.kind, "config", "config before anything else");
        assert_eq!(first.data["shortcuts"][0]["id"], json!("notes"));
        for id in ["notes", "evil.exe", "notes"] {
            let tap = json!({"v":1,"type":"action","data":{"kind":"shortcut","id":id}});
            board.send(Ws::text(tap.to_string())).await.unwrap();
        }
        let mut results = Vec::new();
        while results.len() < 3 {
            if let Ws::Text(t) = board.next().await.unwrap().unwrap() {
                let m = Message::decode(&t).unwrap();
                if m.kind == "action_result" {
                    results.push((
                        m.data["id"].clone(),
                        m.data["ok"].clone(),
                        m.data.get("error").cloned(),
                    ));
                }
            }
        }
        let _ = board.close(None).await;
        // keep reading until the companion has answered the close, so none of its sends hits a
        // dropped pipe (that would end the session as Lost, not Closed)
        while board.next().await.is_some() {}
        results
    });
    let hello = Message::new("hello", json!({}).as_object().unwrap().clone());
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        session::run(
            client,
            hello,
            "t",
            feeds,
            Extras::new(config, Arc::new(handler)),
        ),
    )
    .await
    .expect("the session ended");
    let results = board_task.await.unwrap();
    assert_eq!(result.end, End::Closed);
    // Each answer is sent from its own task, so they may arrive in any order: check them by id.
    let of = |id: &str| -> Vec<_> {
        results
            .iter()
            .filter(|r| r.0 == json!(id))
            .map(|r| (r.1.clone(), r.2.clone()))
            .collect()
    };
    assert_eq!(of("evil.exe"), [(json!(false), Some(json!("unknown id")))]);
    let notes = of("notes");
    assert_eq!(notes.len(), 2);
    assert!(notes.contains(&(json!(true), None)), "{notes:?}");
    // A second tap within the second is refused as PROTOCOL.md says: "too soon", never
    // "timed out", whether or not the first tap's worker is still running.
    assert!(
        notes.contains(&(json!(false), Some(json!("too soon")))),
        "a second tap within the second: {notes:?}"
    );
    assert_eq!(
        runner.0.lock().unwrap().as_slice(),
        ["notepad"],
        "only the configured shortcut ran, once"
    );
}
