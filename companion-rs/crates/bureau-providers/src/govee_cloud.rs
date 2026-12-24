//! Govee's cloud API, for the one thing the LAN protocol can't do: scenes.
//!
//! Colours, whites, brightness and on/off go straight to the light over the local network
//! (`govee.rs`). Scenes (Sunrise, Aurora, the user's own DIY scenes) only exist in Govee's cloud,
//! so a light's scenes are listed and started through the Govee developer API:
//! <https://developer.govee.com/reference/get-light-scene>
//!
//! Needs an API key (Govee Home app > Profile > Settings > Apply for API Key), kept in the
//! keychain as `govee-api-key` (or `BUREAU_GOVEE_KEY`). Without one the lights simply have no
//! scenes. The key goes in one header (`Govee-API-Key`) of a request to Govee's own host through
//! the `Service::Govee` web door, and nowhere else: it is not in the URL, the body, an error text
//! or the log.
//!
//! Bluetooth lights have no cloud scenes: their built-in ones are in `govee_ble.rs`. A group never
//! offers scenes (`lights.rs`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bureau_core::actions::ActionError;
use bureau_core::secrets::Token;
use bureau_core::text::printable;
use serde_json::{Value, json};

use crate::web::{Failure, Method, WebError, WebGet, WebRequest};

pub const API: &str = "https://openapi.api.govee.com/router/api/v1";
/// A model with every scene Govee has is well under this.
const MAX_BYTES: usize = 1 << 20;
/// What the board shows per light.
pub const MAX_SCENES: usize = 8;
/// Characters; the board cuts it shorter.
const NAME_MAX: usize = 64;
/// Characters of Govee's own message kept for the log.
const REFUSAL_MAX: usize = 60;
/// Under the companion's 10 s action timeout.
const TIMEOUT: Duration = Duration::from_secs(8);

/// Which of Govee's two lists a scene is from. The user's own come first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SceneKind {
    Diy,
    Light,
}

impl SceneKind {
    /// The capability instance Govee names it by.
    pub fn instance(self) -> &'static str {
        match self {
            SceneKind::Diy => "diyScene",
            SceneKind::Light => "lightScene",
        }
    }

    fn from_instance(instance: &str) -> Option<Self> {
        match instance {
            "diyScene" => Some(SceneKind::Diy),
            "lightScene" => Some(SceneKind::Light),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub name: String,
    pub kind: SceneKind,
    /// Passed back to Govee exactly as it gave it (`{"id":…, "paramId":…}` or a number).
    pub value: Value,
}

/// `value` as compact JSON with its keys sorted (Python's `json.dumps(sort_keys=True,
/// separators=(",", ":"))`; this build keeps keys in the order they came).
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical(&map[k])))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

impl Scene {
    /// The id the board names it by: the same scene keeps it when Govee's list changes, so a tap
    /// on a list the board showed before a refresh can't start a different scene. `s` and six hex
    /// digits (the board takes 1-7 of `[A-Za-z0-9_-]`). Not from the name, which Govee may change.
    pub fn sid(&self) -> String {
        let key = format!("{}{}", self.kind.instance(), canonical(&self.value));
        let digest = bureau_core::tls::sha256_hex(key.as_bytes());
        format!("s{}", &digest[..6])
    }
}

/// A `/device/scenes` or `/device/diy-scenes` reply's scenes; none for anything unexpected.
pub fn parse_scenes(reply: &Value) -> Vec<Scene> {
    let mut out = Vec::new();
    let Some(caps) = reply
        .get("payload")
        .and_then(|p| p.get("capabilities"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    for cap in caps {
        let Some(cap) = cap.as_object() else {
            continue;
        };
        if cap.get("type").and_then(Value::as_str) != Some("devices.capabilities.dynamic_scene") {
            continue;
        }
        let Some(kind) = cap
            .get("instance")
            .and_then(Value::as_str)
            .and_then(SceneKind::from_instance)
        else {
            continue;
        };
        let Some(options) = cap
            .get("parameters")
            .and_then(|p| p.get("options"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for opt in options {
            let (Some(name), Some(value)) =
                (opt.get("name").and_then(Value::as_str), opt.get("value"))
            else {
                continue;
            };
            // Govee's text goes to the board and the log: no control characters, and a name
            // that is nothing but those is no name. (64 characters, so the config can match it;
            // the board gets a shorter cut.)
            let name = printable(name, usize::MAX);
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            // An integer or an object, never a bool, a float or text.
            if !(value.is_object() || value.is_i64() || value.is_u64()) {
                continue;
            }
            out.push(Scene {
                name: name.chars().take(NAME_MAX).collect(),
                kind,
                value: value.clone(),
            });
        }
    }
    out
}

/// The scenes the board shows: the ones named in the config (in that order, matched without
/// regard to case), else the user's DIY scenes and then Govee's, up to `MAX_SCENES`.
pub fn pick_scenes(available: &[Scene], wanted: &[String]) -> Vec<Scene> {
    let mut ordered: Vec<&Scene> = available.iter().collect();
    ordered.sort_by_key(|s| s.kind); // stable: Govee's own order within a list
    if wanted.is_empty() {
        return ordered.into_iter().take(MAX_SCENES).cloned().collect();
    }
    let mut by_name: HashMap<String, &Scene> = HashMap::new();
    for s in ordered {
        by_name.entry(s.name.to_lowercase()).or_insert(s);
    }
    let mut out: Vec<Scene> = Vec::new();
    for name in wanted {
        if let Some(s) = by_name.get(&name.trim().to_lowercase())
            && !out.contains(s)
        {
            out.push((*s).clone());
        }
    }
    out.truncate(MAX_SCENES);
    out
}

/// What the lights need of the cloud, so their tests need no network.
pub trait SceneCloud: Send + Sync {
    /// Blocking (network). Every scene the light has: its DIY scenes, then Govee's. The text of
    /// an error carries no key; a refused key is `Failure::refused`.
    fn scenes(&self, sku: &str, device: &str) -> Result<Vec<Scene>, Failure>;

    /// Blocking (network). Err is a reason for the board when Govee refuses.
    fn run_scene(&self, sku: &str, device: &str, scene: &Scene) -> Result<(), ActionError>;
}

/// Why a call gave nothing: the board's reason, and a text for the log.
struct Fail {
    reason: &'static str,
    why: String,
}

impl Fail {
    fn new(reason: &'static str, why: impl Into<String>) -> Self {
        Self {
            reason,
            why: why.into(),
        }
    }

    /// For the scene fetcher's retry cycle: a 401 or a 403 is the key refused.
    fn failure(self) -> Failure {
        Failure {
            refused: self.reason == "permission denied",
            ..Failure::new(self.why)
        }
    }
}

/// `Govee refused it (code 400: device not found)`: what Govee says in a 200 reply's body, for
/// the log. Its text is cleaned, cut short and never carries the key.
fn refusal(value: &Value, code: Option<i64>, key: &str) -> String {
    let said = ["msg", "message"]
        .iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))
        .map(|m| printable(&bureau_core::text::scrub(m, &[key]), REFUSAL_MAX))
        .filter(|m| !m.trim().is_empty());
    match (code, said) {
        (Some(c), Some(m)) => format!("Govee refused it (code {c}: {})", m.trim()),
        (Some(c), None) => format!("Govee refused it (code {c})"),
        (None, Some(m)) => format!("Govee refused it (no code: {})", m.trim()),
        (None, None) => "Govee refused it (no code)".into(),
    }
}

pub struct GoveeCloud {
    key: Token,
    web: Arc<dyn WebGet>,
}

/// A request id no two calls share (Govee echoes it; it does not check it).
fn request_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("bureau-{now:x}-{:x}", COUNT.fetch_add(1, Ordering::Relaxed))
}

impl GoveeCloud {
    /// `web` must be the `Service::Govee` door: it holds the host and the one header.
    pub fn new(key: Token, web: Arc<dyn WebGet>) -> Self {
        Self { key, web }
    }

    fn call(&self, path: &str, payload: Value) -> Result<Value, Fail> {
        let body = json!({"requestId": request_id(), "payload": payload}).to_string();
        let url = format!("{API}{path}");
        let headers = [
            ("Govee-API-Key", self.key.expose()),
            ("Content-Type", "application/json"),
        ];
        let reply = self
            .web
            .call(&WebRequest {
                method: Method::Post,
                url: &url,
                headers: &headers,
                body: Some(body.as_bytes()),
                max_bytes: MAX_BYTES,
                timeout: TIMEOUT,
            })
            .map_err(|e| match e {
                WebError::Status(code) => Fail::new("failed", format!("HTTP {code}")),
                WebError::Failed(why) => Fail::new(
                    if why.ends_with("timed out") {
                        "timed out"
                    } else {
                        "failed"
                    },
                    why,
                ),
            })?;
        match reply.status {
            200..=299 => {}
            429 => return Err(Fail::new("too soon", "too soon (HTTP 429)")),
            401 | 403 => {
                return Err(Fail::new(
                    "permission denied",
                    format!("permission denied (HTTP {})", reply.status),
                ));
            }
            other => return Err(Fail::new("failed", format!("HTTP {other}"))),
        }
        let value: Value = serde_json::from_slice(&reply.body)
            .map_err(|_| Fail::new("failed", "Govee's reply is not JSON"))?;
        // Govee also answers HTTP 200 with its own code in the body.
        let code = value
            .get("code")
            .and_then(Value::as_f64)
            .filter(|c| c.fract() == 0.0)
            .map(|c| c as i64);
        match code {
            Some(200) => Ok(value),
            Some(429) => Err(Fail::new("too soon", "too soon (code 429)")),
            _ => Err(Fail::new(
                "failed",
                refusal(&value, code, self.key.expose()),
            )),
        }
    }
}

impl SceneCloud for GoveeCloud {
    fn scenes(&self, sku: &str, device: &str) -> Result<Vec<Scene>, Failure> {
        let target = json!({"sku": sku, "device": device});
        let mut found = parse_scenes(
            &self
                .call("/device/diy-scenes", target.clone())
                .map_err(Fail::failure)?,
        );
        found.extend(parse_scenes(
            &self.call("/device/scenes", target).map_err(Fail::failure)?,
        ));
        Ok(found)
    }

    fn run_scene(&self, sku: &str, device: &str, scene: &Scene) -> Result<(), ActionError> {
        self.call(
            "/device/control",
            json!({"sku": sku, "device": device, "capability": {
                "type": "devices.capabilities.dynamic_scene",
                "instance": scene.kind.instance(),
                "value": scene.value,
            }}),
        )
        .map(|_| ())
        .map_err(|f| ActionError::new(f.reason))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::WebReply;
    use std::sync::Mutex;

    fn reply(instance: &str, options: Value) -> Value {
        json!({"code": 200, "msg": "success", "payload": {"sku": "H6008", "device": "AA:BB",
            "capabilities": [{"type": "devices.capabilities.dynamic_scene", "instance": instance,
            "parameters": {"dataType": "ENUM", "options": options}}]}})
    }

    fn scene(name: &str, kind: SceneKind, value: Value) -> Scene {
        Scene {
            name: name.into(),
            kind,
            value,
        }
    }

    #[test]
    fn parse_keeps_only_usable_options() {
        let mut raw = reply(
            "lightScene",
            json!([
                {"name": "Sunrise", "value": {"id": 3853, "paramId": 4280}},
                {"name": " Aurora ", "value": 12},
                {"name": "", "value": 1}, {"name": null, "value": 1},
                {"name": "Bool", "value": true}, {"name": "Text", "value": "x"},
                {"name": "Float", "value": 1.5}, "junk",
            ]),
        );
        let caps = raw["payload"]["capabilities"].as_array_mut().unwrap();
        caps.push(
            json!({"type": "devices.capabilities.on_off", "instance": "powerSwitch",
            "parameters": {"options": [{"name": "on", "value": 1}]}}),
        );
        caps.push(
            json!({"type": "devices.capabilities.dynamic_scene", "instance": "snapshot",
            "parameters": {"options": [{"name": "Snap", "value": 1}]}}),
        );
        assert_eq!(
            parse_scenes(&raw),
            [
                scene(
                    "Sunrise",
                    SceneKind::Light,
                    json!({"id": 3853, "paramId": 4280})
                ),
                scene("Aurora", SceneKind::Light, json!(12)),
            ]
        );
        for junk in [
            json!(null),
            json!([]),
            json!({"payload": null}),
            json!({"payload": {"capabilities": "x"}}),
            json!({"payload": {"capabilities": [{"type": "devices.capabilities.dynamic_scene",
                "instance": "lightScene", "parameters": "x"}]}}),
        ] {
            assert!(parse_scenes(&junk).is_empty(), "{junk}");
        }
    }

    #[test]
    fn a_long_name_is_cut_at_64_characters() {
        let long = "é".repeat(100);
        let raw = reply("diyScene", json!([{"name": long, "value": 1}]));
        assert_eq!(parse_scenes(&raw)[0].name.chars().count(), 64);
    }

    #[test]
    fn pick_by_name_else_diy_first() {
        let light: Vec<Scene> = (0..10)
            .map(|k| scene(&format!("L{k}"), SceneKind::Light, json!(k)))
            .collect();
        let diy = [
            scene("Mine", SceneKind::Diy, json!(99)),
            scene("L3", SceneKind::Diy, json!(98)),
        ];
        let all: Vec<Scene> = light.iter().chain(&diy).cloned().collect();
        let first: Vec<Scene> = diy.iter().chain(&light).take(8).cloned().collect();
        assert_eq!(pick_scenes(&all, &[]), first);
        // Named: in the config's order, without regard to case, a DIY scene before Govee's of the
        // same name, missing and repeated names skipped.
        let wanted: Vec<String> = ["l3", "nope", "MINE", "L3", "L0"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            pick_scenes(&all, &wanted),
            [diy[1].clone(), diy[0].clone(), light[0].clone()]
        );
        let names: Vec<String> = (0..10).map(|k| format!("L{k}")).collect();
        assert_eq!(pick_scenes(&light, &names), light[..8]);
    }

    #[test]
    fn scene_ids_are_stable_and_fit_the_board() {
        let a = scene("Sunrise", SceneKind::Light, json!({"paramId": 2, "id": 1}));
        let renamed = scene("Renamed", SceneKind::Light, json!({"id": 1, "paramId": 2}));
        assert_eq!(a.sid(), renamed.sid(), "by what it runs, not its name");
        assert_ne!(
            a.sid(),
            scene("Sunrise", SceneKind::Diy, json!({"id": 1, "paramId": 2})).sid()
        );
        assert_ne!(
            a.sid(),
            scene("Sunrise", SceneKind::Light, json!({"id": 1, "paramId": 3})).sid()
        );
        assert_eq!(a.sid().len(), bureau_core::board_slots::SCENE_ID);
        assert!(a.sid().bytes().all(|b| b.is_ascii_alphanumeric()));
    }

    /// The ids Python's `Scene.sid` gave (pinned as literals, from Python's own hash of
    /// `lightScene{"id":1,"paramId":2}` and `diyScene7`), so a board that still shows an old list
    /// taps the same scenes.
    #[test]
    fn scene_ids_are_the_ones_python_made() {
        assert_eq!(
            canonical(&json!({"paramId": 2, "id": 1})),
            r#"{"id":1,"paramId":2}"#
        );
        assert_eq!(canonical(&json!(7)), "7");
        let light = scene("x", SceneKind::Light, json!({"paramId": 2, "id": 1}));
        assert_eq!(light.sid(), "s763c47");
        assert_eq!(scene("x", SceneKind::Diy, json!(7)).sid(), "s81f89a");
    }

    #[test]
    fn a_name_loses_its_control_characters_and_one_that_is_only_those_is_skipped() {
        let raw = reply(
            "lightScene",
            json!([
                {"name": "Sun\u{1b}[31mrise\r\nforged", "value": 1},
                {"name": "\u{1b}\u{7}\n \t", "value": 2},
                {"name": "  Calm  ", "value": 3},
            ]),
        );
        let names: Vec<String> = parse_scenes(&raw).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Sun[31mriseforged", "Calm"]);
    }

    /// What one request carried: its address, its headers and its JSON body.
    type Seen = (String, Vec<(String, String)>, Value);

    /// A fake Govee: records each request, answers from a script.
    #[derive(Default)]
    struct Fake {
        seen: Mutex<Vec<Seen>>,
        script: Mutex<Vec<Result<WebReply, WebError>>>,
    }

    impl Fake {
        fn answering(script: Vec<Result<WebReply, WebError>>) -> Arc<Self> {
            Arc::new(Self {
                seen: Mutex::default(),
                script: Mutex::new(script.into_iter().rev().collect()),
            })
        }
    }

    impl WebGet for Fake {
        fn get(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: usize,
            _: Duration,
        ) -> Result<Vec<u8>, WebError> {
            Err(WebError::Failed("a GET".into()))
        }

        fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
            assert_eq!(request.method, Method::Post);
            assert!(request.timeout <= Duration::from_secs(9));
            self.seen.lock().unwrap().push((
                request.url.to_string(),
                request
                    .headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect(),
                serde_json::from_slice(request.body.unwrap()).unwrap(),
            ));
            self.script.lock().unwrap().pop().expect("a scripted reply")
        }
    }

    fn ok(body: &Value) -> Result<WebReply, WebError> {
        Ok(WebReply {
            status: 200,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        })
    }

    fn status(code: u16) -> Result<WebReply, WebError> {
        Ok(WebReply {
            status: code,
            ..WebReply::default()
        })
    }

    const KEY: &str = "k-123-SECRET";

    #[test]
    fn the_key_is_sent_in_its_header_only_and_scenes_come_diy_first() {
        let web = Fake::answering(vec![
            ok(&reply("diyScene", json!([{"name": "Mine", "value": 7}]))),
            ok(&reply(
                "lightScene",
                json!([{"name": "Sunrise", "value": {"id": 1, "paramId": 2}}]),
            )),
            ok(&json!({"code": 200})),
        ]);
        let cloud = GoveeCloud::new(Token::new(KEY), web.clone());
        let found = cloud.scenes("H6008", "AA:BB").unwrap();
        assert_eq!(
            found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["Mine", "Sunrise"]
        );
        cloud.run_scene("H6008", "AA:BB", &found[1]).unwrap();

        let seen = web.seen.lock().unwrap();
        let urls: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://openapi.api.govee.com/router/api/v1/device/diy-scenes",
                "https://openapi.api.govee.com/router/api/v1/device/scenes",
                "https://openapi.api.govee.com/router/api/v1/device/control",
            ]
        );
        for (url, headers, body) in seen.iter() {
            assert!(!url.contains(KEY) && !body.to_string().contains(KEY));
            let carrying: Vec<_> = headers.iter().filter(|(_, v)| v == KEY).collect();
            assert_eq!(carrying.len(), 1);
            assert_eq!(carrying[0].0, "Govee-API-Key");
            assert!(body["requestId"].as_str().is_some_and(|s| !s.is_empty()));
        }
        assert_eq!(
            seen[0].2["payload"],
            json!({"sku": "H6008", "device": "AA:BB"})
        );
        assert_eq!(
            seen[2].2["payload"]["capability"],
            json!({"type": "devices.capabilities.dynamic_scene", "instance": "lightScene",
                "value": {"id": 1, "paramId": 2}})
        );
    }

    #[test]
    fn two_requests_do_not_share_an_id() {
        assert_ne!(request_id(), request_id());
    }

    #[test]
    fn errors_become_the_boards_reasons_and_never_carry_the_key() {
        let run = |reply: Result<WebReply, WebError>| {
            let cloud = GoveeCloud::new(Token::new(KEY), Fake::answering(vec![reply]));
            cloud.run_scene("H", "D", &scene("S", SceneKind::Light, json!(1)))
        };
        for (reply, reason) in [
            (status(429), "too soon"),
            (status(401), "permission denied"),
            (status(403), "permission denied"),
            (status(500), "failed"),
            (status(302), "failed"),
            (
                ok(&json!({"code": 400, "msg": "Parameter value out of range"})),
                "failed",
            ),
            (ok(&json!({"code": 429})), "too soon"),
            (ok(&json!([1])), "failed"),
            (ok(&json!({})), "failed"),
            (
                Ok(WebReply {
                    status: 200,
                    headers: vec![],
                    body: b"not json".to_vec(),
                }),
                "failed",
            ),
            (Err(WebError::Status(404)), "failed"),
            (
                Err(WebError::Failed(
                    "couldn't reach openapi.api.govee.com".into(),
                )),
                "failed",
            ),
            (
                Err(WebError::Failed("openapi.api.govee.com timed out".into())),
                "timed out",
            ),
        ] {
            assert_eq!(
                run(reply.clone()),
                Err(ActionError::new(reason)),
                "{reply:?}"
            );
        }
        // The list call: the text for the log, and nothing from a failed first call is half used.
        let web = Fake::answering(vec![status(401)]);
        let err = GoveeCloud::new(Token::new(KEY), web.clone())
            .scenes("H", "D")
            .unwrap_err();
        assert_eq!(err, Failure::refused("permission denied (HTTP 401)"));
        assert_eq!(
            web.seen.lock().unwrap().len(),
            1,
            "stops at the first refusal"
        );
        let web = Fake::answering(vec![ok(&reply("diyScene", json!([]))), status(429)]);
        let err = GoveeCloud::new(Token::new(KEY), web)
            .scenes("H", "D")
            .unwrap_err()
            .text;
        assert!(err.starts_with("too soon") && !err.contains(KEY), "{err}");
    }

    #[test]
    fn a_refusal_says_govees_code_and_message_without_the_key() {
        let say = |v: Value| {
            let code = v.get("code").and_then(Value::as_i64);
            refusal(&v, code, KEY)
        };
        assert_eq!(
            say(json!({"code": 400, "message": "bad\u{1b}[31m sku"})),
            "Govee refused it (code 400: bad[31m sku)"
        );
        assert_eq!(say(json!({})), "Govee refused it (no code)");
        let echoed = say(json!({"code": 400, "msg": format!("key {KEY} is odd")}));
        assert!(!echoed.contains(KEY), "{echoed}");
        assert!(say(json!({"code": 1, "msg": "x".repeat(500)})).len() < 100);
    }
}
