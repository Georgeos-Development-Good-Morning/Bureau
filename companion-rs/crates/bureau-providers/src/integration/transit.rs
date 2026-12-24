//! Transit: the Transit tab's one source, the one `TransitSection::source` names (the rule the
//! settings window shows too): the Transit app's API when `[transit_app]` has a key and stops,
//! else STM's (`[transit]`). Sent as `transit`; no actions.
//!
//! Built once: the source's call budget, backoff and last reading outlive a session.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::config::transit::TransitSource;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::secrets::{self, Token};

use super::{Integration, Outside, Report};
use crate::stm::{StmConfig, StmTransit};
use crate::transit::{TransitApp, TransitAppConfig, TransitFeed, TransitRead};
use crate::web::Service;

const NAME: &str = "Transit";

pub struct TransitIntegration {
    source: Arc<dyn TransitRead>,
}

impl TransitIntegration {
    /// Which source runs (`TransitSection::source`), or why neither does. A key is looked up
    /// only when its section is in config.toml, and only whether it is saved is said.
    pub fn report(cfg: &Config, outside: &Outside) -> Report {
        plan(cfg, outside).0
    }

    /// Absent when neither source has a key and something to show. A key is looked up only
    /// when its section is in config.toml. Anything wrong with the settings is logged here.
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let (report, choice) = plan(cfg, outside);
        report.log_warnings();
        let Some(choice) = choice else {
            return (report, None);
        };
        let service = match choice {
            Choice::App(_) => Service::Transit,
            Choice::Stm(_) => Service::Stm,
        };
        let (web, clock) = match outside.internet.web(service) {
            Ok(p) => p,
            Err(why) => return (report.failed(why), None),
        };
        let source: Arc<dyn TransitRead> = match choice {
            Choice::App(app) => Arc::new(TransitApp::new(app, web, clock)),
            Choice::Stm(stm) => Arc::new(StmTransit::new(stm, web, clock)),
        };
        if !source.available() {
            return (report.failed("its source has nothing to show"), None);
        }
        (report, Some(Self { source }))
    }

    /// The source it reads.
    pub fn source(&self) -> Arc<dyn TransitRead> {
        self.source.clone()
    }
}

/// The source that runs, with its settings and key.
enum Choice {
    App(TransitAppConfig),
    Stm(StmConfig),
}

/// The one decision `report` and `open` share: the report, and the source when it is on.
fn plan(cfg: &Config, outside: &Outside) -> (Report, Option<Choice>) {
    let mut notes = Vec::new();
    let section = cfg.transit(&mut notes);
    if section.app.is_none() && section.stm.is_none() {
        let off = if notes.is_empty() {
            Report::not_configured(
                NAME,
                "not configured ([transit_app] or [transit] in config.toml)",
            )
        } else {
            Report::unavailable(NAME, "off: a bad value in its settings (see the warning)")
        };
        return (off.with_warnings(notes), None);
    }
    let key = |name| (outside.secret)(name);
    let app_key = section.app.as_ref().map(|_| key(secrets::TRANSIT.name));
    let stm_key = section.stm.as_ref().map(|_| key(secrets::STM.name));
    let saved = |k: &Option<Token>| k.as_ref().is_some_and(|k| !k.is_empty());
    let (app_saved, stm_saved) = (saved(&app_key), saved(&stm_key));
    let source = section.source(app_saved, stm_saved);
    let app = section
        .app
        .zip(app_key)
        .map(|(app, k)| TransitAppConfig::from_section(app, outside.dir, k, &mut notes));
    let stm = section
        .stm
        .zip(stm_key)
        .map(|(stm, k)| StmConfig::from_section(stm, k, &mut notes));
    let stops = |n: usize| format!("{n} stop{}", if n == 1 { "" } else { "s" });
    let (report, choice) = match (source, app, stm) {
        (TransitSource::App, Some(app), _) => (
            Report::on(
                NAME,
                vec![format!("the Transit app, {}", stops(app.stops.len()))],
            ),
            Choice::App(app),
        ),
        (TransitSource::Stm, _, Some(stm)) => (
            Report::on(
                NAME,
                vec![format!(
                    "STM, {}{}",
                    stops(stm.stops.len()),
                    if stm.metro { " and the metro" } else { "" }
                )],
            ),
            Choice::Stm(stm),
        ),
        (_, app, stm) => {
            let mut why = Vec::new();
            if app.is_some() {
                why.push(if app_saved {
                    "the Transit app has no stops".to_string()
                } else {
                    format!("the Transit app has no {}", secrets::TRANSIT.label)
                });
            }
            if stm.is_some() {
                why.push(if stm_saved {
                    "STM has neither the metro nor a stop".to_string()
                } else {
                    format!("STM has no {}", secrets::STM.label)
                });
            }
            let off = Report::unavailable(NAME, why.join("; "));
            return (off.with_warnings(notes), None);
        }
    };
    (report.with_warnings(notes), Some(choice))
}

impl Integration for TransitIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let source = self.source.clone();
        vec![(
            spec(move || Box::new(TransitFeed::new(source.clone()))),
            Refresher::new(),
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{caps, outside};
    use super::super::{Internet, Plumbing, State};
    use super::*;
    use crate::web::{Clock, SystemClock, WebError, WebGet};
    use bureau_core::config::parse;
    use serde_json::json;
    use std::path::Path;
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

    fn door(web: &Arc<Recorder>) -> Plumbing {
        Ok((
            web.clone() as Arc<dyn WebGet>,
            Arc::new(SystemClock::new()) as Arc<dyn Clock>,
        ))
    }

    fn open(text: &str, keys: &[&str], web: &Arc<Recorder>) -> Option<TransitIntegration> {
        let cfg = parse(text).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let secret = |name: &str| Token::new(if keys.contains(&name) { "k" } else { "" });
        let internet = Internet::offline().with_web(|_| door(web));
        TransitIntegration::open(&cfg, &outside(dir.path(), &secret, internet)).1
    }

    /// The service whose door the integration asked for (the door then refuses).
    fn asked_for(text: &str, keys: &[&str]) -> Option<Service> {
        let cfg = parse(text).unwrap();
        let asked = Mutex::new(None);
        let secret = |name: &str| Token::new(if keys.contains(&name) { "k" } else { "" });
        let internet = Internet::offline().with_web(|service| {
            *asked.lock().unwrap() = Some(service);
            Err("stop here".into())
        });
        assert!(
            TransitIntegration::open(&cfg, &outside(Path::new("."), &secret, internet))
                .1
                .is_none(),
            "no HTTPS client means no transit and no crash"
        );
        asked.into_inner().unwrap()
    }

    const APP: &str =
        "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n";
    const STM: &str = "[transit]\nmetro = true\n";

    fn caps_of(t: Option<TransitIntegration>) -> Vec<&'static str> {
        t.map(|t| caps(&t)).unwrap_or_default()
    }

    #[test]
    fn transit_is_there_only_with_a_key_and_something_to_show() {
        let web = Arc::new(Recorder::default());
        assert_eq!(caps_of(open(APP, &["transit"], &web)), ["transit"]);
        assert_eq!(
            caps_of(open(STM, &["stm"], &web)),
            ["transit"],
            "metro status alone is enough"
        );
        assert!(open(APP, &[], &web).is_none(), "no key: no capability");
        assert!(open(STM, &[], &web).is_none());
        assert!(open("", &["transit", "stm"], &web).is_none(), "no section");
        assert!(
            open("[transit_app]\n", &["transit"], &web).is_none(),
            "no stops"
        );
        assert!(
            web.urls.lock().unwrap().is_empty(),
            "choosing a source asks nothing"
        );
    }

    /// The source that runs or why none does, without a key's value; the section's notes are
    /// its warnings.
    #[test]
    fn the_report_names_the_source_or_why_there_is_none() {
        let report = |text: &str, keys: &[&str]| {
            let secret =
                |name: &str| Token::new(if keys.contains(&name) { "SENTINEL" } else { "" });
            let cfg = parse(text).unwrap();
            TransitIntegration::report(&cfg, &outside(Path::new("."), &secret, Internet::offline()))
        };
        assert_eq!(
            report("", &["transit"]),
            Report::not_configured(
                "Transit",
                "not configured ([transit_app] or [transit] in config.toml)"
            )
        );
        let app = report(APP, &["transit"]);
        assert_eq!(app.lines, ["the Transit app, 1 stop"]);
        assert!(app.is_on() && app.warnings.is_empty());
        let both = format!("{APP}{STM}");
        let stm = report(&both, &["stm"]);
        assert_eq!(stm.lines, ["STM, 0 stops and the metro"]);
        assert_eq!(
            stm.warnings.len(),
            1,
            "the Transit app's missing key: {stm:?}"
        );
        let none = report(&both, &[]);
        assert_eq!(none.state, State::Unavailable);
        assert_eq!(
            none.lines,
            ["the Transit app has no Transit key; STM has no STM key"]
        );
        assert_eq!(
            report("[transit_app]\n", &["transit"]).lines,
            ["the Transit app has no stops"]
        );
        let bad = report(
            "[transit_app]\nhours = [\"weekdays 7-9\"]\n[[transit_app.stops]]\nstop = \"STM:1\"\n",
            &["transit"],
        );
        assert_eq!(bad.state, State::Unavailable, "{bad:?}");
        assert!(!bad.warnings.is_empty());
        for r in [app, stm, none, bad] {
            assert!(!format!("{r:?}").contains("SENTINEL"));
        }
    }

    #[test]
    fn the_transit_app_wins_over_stm_when_it_is_set_up() {
        let web = Arc::new(Recorder::default());
        let both = format!("{APP}{STM}");
        open(&both, &["transit", "stm"], &web)
            .unwrap()
            .source()
            .read();
        let urls = web.urls.lock().unwrap().clone();
        assert!(
            urls.len() == 1 && urls[0].starts_with(crate::transit::API),
            "{urls:?}"
        );
        // without the app's key it is STM's
        let web = Arc::new(Recorder::default());
        open(&both, &["stm"], &web).unwrap().source().read();
        assert_eq!(web.urls.lock().unwrap()[0], crate::stm::STATUS_URL);
    }

    /// Each source asks for the door of its own service, so no door is shared between them.
    #[test]
    fn each_transit_source_gets_the_door_of_its_own_service() {
        assert_eq!(asked_for(APP, &["transit"]), Some(Service::Transit));
        assert_eq!(asked_for(STM, &["stm"]), Some(Service::Stm));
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
                let runs = match asked_for(text, keys) {
                    Some(Service::Transit) => "Transit app",
                    Some(Service::Stm) => "STM",
                    _ => "none",
                };
                let cfg = parse(text).unwrap();
                let view = bureau_core::config_view::ConfigView::new(&cfg, &|n| keys.contains(&n));
                assert_eq!(view.transit.source, runs, "{text:?} with {keys:?}");
            }
        }
    }

    #[test]
    fn a_key_is_only_looked_up_for_a_section_that_is_there() {
        let asked = Mutex::new(Vec::<String>::new());
        let cfg = parse("[transit]\n").unwrap();
        let secret = |name: &str| {
            asked.lock().unwrap().push(name.to_string());
            Token::new("k")
        };
        let _ =
            TransitIntegration::open(&cfg, &outside(Path::new("."), &secret, Internet::offline()));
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
        assert!(open(&bad, &["transit"], &web).is_none());
        // ... and a [transit] with a key still works beside it
        let mixed = format!("{bad}{STM}");
        open(&mixed, &["transit", "stm"], &web)
            .unwrap()
            .source()
            .read();
        assert_eq!(web.urls.lock().unwrap()[0], crate::stm::STATUS_URL);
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
        let t = open(APP, &["transit"], &web).unwrap();
        let (make, _) = t.feeds().into_iter().next().unwrap();
        let mut feed = make();
        let policy = feed.policy();
        assert!(policy.always);
        let payload = feed
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        let message = bureau_core::protocol::Message::new(feed.name(), payload);
        let decoded = bureau_core::protocol::Message::decode(&message.encode()).unwrap();
        assert_eq!(decoded.kind, "transit");
        assert_eq!(
            serde_json::Value::Object(decoded.data),
            json!({"departures": [{"route": "117", "label": "O'Brien / de Salaberry", "minutes": [4, 14]}]})
        );
    }
}
