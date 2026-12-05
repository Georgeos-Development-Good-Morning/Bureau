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

use super::{Integration, Outside};
use crate::stm::{StmConfig, StmTransit};
use crate::transit::{TransitApp, TransitAppConfig, TransitFeed, TransitRead};
use crate::web::Service;

pub struct TransitIntegration {
    source: Arc<dyn TransitRead>,
}

impl TransitIntegration {
    /// None when neither source has a key and something to show. A key is looked up only when
    /// its section is in config.toml. Anything wrong with the settings is logged here.
    pub fn open(cfg: &Config, outside: &Outside) -> Option<Self> {
        let mut notes = Vec::new();
        let section = cfg.transit(&mut notes);
        let key = |name| (outside.secret)(name);
        let app_key = section.app.as_ref().map(|_| key(secrets::TRANSIT.name));
        let stm_key = section.stm.as_ref().map(|_| key(secrets::STM.name));
        let saved = |k: &Option<Token>| k.as_ref().is_some_and(|k| !k.is_empty());
        let source = section.source(saved(&app_key), saved(&stm_key));
        let app = section
            .app
            .zip(app_key)
            .map(|(app, k)| TransitAppConfig::from_section(app, outside.dir, k, &mut notes));
        let stm = section
            .stm
            .zip(stm_key)
            .map(|(stm, k)| StmConfig::from_section(stm, k, &mut notes));
        super::log_notes(notes);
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
        let (web, clock) = match outside.internet.web(service) {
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
        source.available().then_some(Self { source })
    }

    /// The source it reads.
    pub fn source(&self) -> Arc<dyn TransitRead> {
        self.source.clone()
    }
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
    use super::super::{Internet, Plumbing};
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
        TransitIntegration::open(&cfg, &outside(dir.path(), &secret, internet))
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
            TransitIntegration::open(&cfg, &outside(Path::new("."), &secret, internet)).is_none(),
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
        assert!(policy.always && policy.backoff);
        let payload = feed.read().unwrap().unwrap();
        let message = bureau_core::protocol::Message::new(feed.name(), payload);
        let decoded = bureau_core::protocol::Message::decode(&message.encode()).unwrap();
        assert_eq!(decoded.kind, "transit");
        assert_eq!(
            serde_json::Value::Object(decoded.data),
            json!({"departures": [{"route": "117", "label": "O'Brien / de Salaberry", "minutes": [4, 14]}]})
        );
    }
}
