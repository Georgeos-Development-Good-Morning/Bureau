//! A session with the real feeds over an in-memory WebSocket: `media` then a cover frame of the
//! size the board asked for, with `config` first.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::protocol::Message;
use bureau_core::session::{self, End, Extras, IgnoreBoard};
use bureau_providers::media::{MediaFeed, MediaProvider, MediaState, NowPlaying};
use bureau_providers::{Cpu, Stats, StatsFeed, StatsProvider, StatsSource};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::duplex;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::protocol::Role;

struct Player(Vec<u8>);
impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            playing: true,
            title: Some("Song".into()),
            artist: Some("Band".into()),
            ..NowPlaying::default()
        }
    }
    fn control(
        &self,
        _c: bureau_core::actions::MediaCommand,
    ) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn artwork(&self) -> Option<Vec<u8>> {
        Some(self.0.clone())
    }
}
struct Cpu1;
impl StatsProvider for Cpu1 {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu"]
    }
    fn read(&mut self) -> Stats {
        Stats {
            cpu: Some(Cpu {
                load: Some(1.0),
                temp: None,
            }),
            ..Stats::default()
        }
    }
}

#[tokio::test]
async fn config_then_stats_then_media_then_a_352_cover() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(80, 80, image::Rgb([29, 185, 84]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let player: Arc<dyn MediaProvider> = Arc::new(Player(png.into_inner()));
    let feeds = FeedSet::new(vec![
        spec(|| {
            Box::new(StatsFeed::new(vec![StatsSource {
                name: "t",
                provider: Box::new(Cpu1),
            }]))
        }),
        spec(move || {
            Box::new(MediaFeed::new(
                player.clone(),
                CoverSignal::new(),
                MediaState::default(),
            ))
        }),
    ]);
    assert_eq!(
        feeds.capabilities(),
        vec!["stats.cpu", "media", "media.art"]
    );

    let (a, b) = duplex(1 << 20);
    let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
    let mut board = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    let board_task = tokio::spawn(async move {
        board.next().await.unwrap().unwrap(); // hello
        let welcome = json!({"v": 1, "type": "welcome", "data": {"firmware": "t", "art_max": 352}});
        board.send(Ws::text(welcome.to_string())).await.unwrap();
        let mut frames = 0;
        while frames < 5 {
            match board.next().await.unwrap().unwrap() {
                Ws::Text(t) => log.lock().unwrap().push(Message::decode(&t).unwrap().kind),
                Ws::Binary(bytes) => {
                    assert!(
                        bytes.starts_with(b"BA") && bytes.len() == 8 + 352 * 352 * 2,
                        "{} bytes",
                        bytes.len()
                    );
                    log.lock().unwrap().push("cover".into());
                }
                _ => continue,
            }
            frames += 1;
        }
        let _ = board.close(None).await;
    });
    let config = Message::new(
        "config",
        json!({"shortcuts": []}).as_object().unwrap().clone(),
    );
    let hello = Message::new("hello", json!({}).as_object().unwrap().clone());
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        session::run(
            client,
            hello,
            "t",
            feeds,
            Extras {
                config: Some(config),
                handler: Arc::new(IgnoreBoard),
            },
        ),
    )
    .await
    .expect("the session ended");
    board_task.await.unwrap();
    assert_eq!(result.end, End::Closed);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0], "config", "{seen:?}");
    for want in ["stats", "media", "cover"] {
        assert!(seen.iter().any(|k| k == want), "{want} missing: {seen:?}");
    }
    let (media, cover) = (
        seen.iter().position(|k| k == "media"),
        seen.iter().position(|k| k == "cover"),
    );
    assert!(media < cover, "the cover follows its message: {seen:?}");
}
