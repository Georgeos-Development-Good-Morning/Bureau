//! `bureau transit-find LAT,LON [--radius M]` (`transit_find` in __main__.py): Transit stops near
//! a place, their routes and the id to put in config.toml. Two API calls, counted against the
//! month's budget in `transit-app-state.json` like any other (the budget is 1,500 a month).
//!
//! The key comes from `$BUREAU_TRANSIT_KEY` or the keychain and travels in a header only; it is
//! never printed (the text of an error is scrubbed of it by the Transit source).

use std::path::Path;
use std::sync::Arc;

use bureau_core::secrets::Token;
use bureau_providers::transit::{STATE_FILE, TransitApp, TransitAppConfig, find_stops};
use bureau_providers::web::{Clock, WebGet};

use crate::console::Console;

/// "45.5017,-73.5673" (spaces allowed) as latitude and longitude, within -90..90 and -180..180.
pub fn parse_place(text: &str) -> Option<(f64, f64)> {
    let (lat, lon) = text.split_once(',')?;
    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|f| f.is_finite());
    let (lat, lon) = (num(lat)?, num(lon)?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

/// Returns the exit code. `key` is empty when none is set.
pub fn run(
    place: &str,
    radius: u32,
    key: &str,
    dir: &Path,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    con: &mut dyn Console,
) -> i32 {
    let Some((lat, lon)) = parse_place(place) else {
        con.say("give the place as latitude,longitude, e.g. 45.5017,-73.5673 (right-click it in a map app)");
        return 2;
    };
    if key.is_empty() {
        con.say("no Transit API key yet; save one on the Keys & tokens page of Bureau's settings, or set $BUREAU_TRANSIT_KEY");
        return 1;
    }
    let source = TransitApp::new(
        TransitAppConfig {
            api_key: Token::new(key),
            state: Some(dir.join(STATE_FILE)),
            ..TransitAppConfig::default()
        },
        web,
        clock,
    );
    let found = match find_stops(&source, lat, lon, radius) {
        Ok(f) => f,
        Err(e) => {
            con.say(&format!(
                "the Transit API didn't answer: {}",
                bureau_core::text::scrub(&e, &[key])
            ));
            return 1;
        }
    };
    if found.is_empty() {
        con.say(&format!(
            "no stops within {radius} m; try a bigger --radius"
        ));
        return 1;
    }
    for s in &found {
        let code = if s.code.is_empty() {
            String::new()
        } else {
            format!(" #{}", s.code)
        };
        con.say(&format!("{:>5} m  {}{code}", s.metres, s.name));
        let routes = if s.routes.is_empty() {
            "(none in service now)".to_string()
        } else {
            s.routes.join(", ")
        };
        con.say(&format!("         stop = \"{}\"   routes: {routes}", s.id));
    }
    con.say(&format!(
        "\n({} Transit API calls used this month)",
        source.calls_this_month()
    ));
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_providers::web::{SystemClock, WebError};
    use std::sync::Mutex;
    use std::time::Duration;

    /// Answers each request from a list and keeps what was asked (url, headers).
    type Request = (String, Vec<(String, String)>);

    struct Canned {
        replies: Mutex<Vec<Result<Vec<u8>, WebError>>>,
        seen: Mutex<Vec<Request>>,
    }

    impl Canned {
        fn new(replies: Vec<Result<Vec<u8>, WebError>>) -> Arc<Self> {
            Arc::new(Self {
                replies: Mutex::new(replies.into_iter().rev().collect()),
                seen: Mutex::default(),
            })
        }
    }

    impl WebGet for Canned {
        fn get(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _max: usize,
            _t: Duration,
        ) -> Result<Vec<u8>, WebError> {
            self.seen.lock().unwrap().push((
                url.to_string(),
                headers
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
            ));
            self.replies
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Err(WebError::Failed("no more replies".into())))
        }
    }

    fn json(v: serde_json::Value) -> Result<Vec<u8>, WebError> {
        Ok(v.to_string().into_bytes())
    }

    fn clock() -> Arc<dyn Clock> {
        Arc::new(SystemClock::new())
    }

    #[test]
    fn places_are_two_numbers() {
        assert_eq!(parse_place("45.5017,-73.5673"), Some((45.5017, -73.5673)));
        assert_eq!(parse_place(" 45 , -73 "), Some((45.0, -73.0)));
        assert_eq!(parse_place("-90,180"), Some((-90.0, 180.0)));
        for bad in [
            "", "45", "a,b", "1,2,3", "nan,1", "inf,inf", ",", "45.5;-73", "91,0", "-90.5,0",
            "0,181", "0,-180.1", "1e9,1e9",
        ] {
            assert_eq!(parse_place(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn it_lists_the_stops_with_ids_and_says_how_many_calls_it_used() {
        let dir = tempfile::tempdir().unwrap();
        let web = Canned::new(vec![
            json(serde_json::json!({"stops": [
                {"global_stop_id": "STM:101878", "stop_name": "Sherbrooke / Berri", "stop_code": "101878", "distance": 80},
                {"global_stop_id": "STM:7", "stop_name": "Quiet", "distance": 300}]})),
            json(serde_json::json!({"route_departures": [
                {"global_stop_id": "STM:101878", "route_short_name": "117"},
                {"global_stop_id": "STM:101878", "route_short_name": "24"}]})),
        ]);
        let mut con = Script::default();
        let code = run(
            "45.5017,-73.5673",
            400,
            "k-SECRET-1",
            dir.path(),
            web.clone(),
            clock(),
            &mut con,
        );
        assert_eq!(code, 0, "{}", con.output());
        let out = con.output();
        assert!(out.contains("   80 m  Sherbrooke / Berri #101878"), "{out}");
        assert!(
            out.contains("         stop = \"STM:101878\"   routes: 117, 24"),
            "{out}"
        );
        assert!(out.contains("routes: (none in service now)"), "{out}");
        assert!(
            out.contains("(2 Transit API calls used this month)"),
            "{out}"
        );
        assert!(!out.contains("SECRET"));
        let seen = web.seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "exactly two calls");
        assert!(seen.iter().all(
            |(u, _)| u.starts_with("https://external.transitapp.com/v4/public/")
                && !u.contains("SECRET")
        ));
        assert!(
            seen[0]
                .1
                .iter()
                .any(|(n, v)| n == "apiKey" && v == "k-SECRET-1")
        );
    }

    #[test]
    fn bad_input_and_a_missing_key_cost_no_calls() {
        let dir = tempfile::tempdir().unwrap();
        let web = Canned::new(vec![]);
        let mut con = Script::default();
        assert_eq!(
            run("here", 400, "k", dir.path(), web.clone(), clock(), &mut con),
            2
        );
        assert!(con.output().contains("latitude,longitude"));
        let mut con = Script::default();
        assert_eq!(
            run("1,2", 400, "", dir.path(), web.clone(), clock(), &mut con),
            1
        );
        assert!(con.output().contains("$BUREAU_TRANSIT_KEY"));
        assert!(web.seen.lock().unwrap().is_empty());
        assert!(!dir.path().join(STATE_FILE).exists());
    }

    #[test]
    fn no_stops_and_api_errors_are_said_plainly_without_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut con = Script::default();
        let web = Canned::new(vec![json(serde_json::json!({"stops": []}))]);
        assert_eq!(
            run("1,2", 250, "k-SECRET-1", dir.path(), web, clock(), &mut con),
            1
        );
        assert!(
            con.output()
                .contains("no stops within 250 m; try a bigger --radius"),
            "{}",
            con.output()
        );

        let mut con = Script::default();
        let web = Canned::new(vec![Err(WebError::Status(401))]);
        assert_eq!(
            run("1,2", 400, "k-SECRET-1", dir.path(), web, clock(), &mut con),
            1
        );
        assert!(
            con.output()
                .contains("the Transit API didn't answer: HTTP 401"),
            "{}",
            con.output()
        );

        let mut con = Script::default();
        let web = Canned::new(vec![Err(WebError::Failed(
            "could not reach k-SECRET-1".into(),
        ))]);
        assert_eq!(
            run("1,2", 400, "k-SECRET-1", dir.path(), web, clock(), &mut con),
            1
        );
        assert!(!con.output().contains("SECRET"), "{}", con.output());
    }
}
