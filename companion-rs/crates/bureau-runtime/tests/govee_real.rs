//! Asks the real Govee cloud about the lights in this computer's own config. Prints what Govee
//! answers (status, its code and message, the kinds and counts of scenes), never the API key, a
//! whole device id or a scene's contents. Starts no scene.

use bureau_core::config;
use bureau_core::paths::config_dir;
use bureau_core::secrets::{GOVEE, system};
use bureau_providers::govee_cloud::API;
use bureau_providers::web::{Method, Service, WebGet, WebReply, WebRequest};
use bureau_runtime::web_http::HttpWeb;
use serde_json::{Value, json};
use std::time::Duration;

fn summary(reply: &WebReply) -> String {
    let v: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
    let said = v.get("msg").or_else(|| v.get("message"));
    let caps: Vec<String> = v["payload"]["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let n = c["parameters"]["options"].as_array().map_or(0, Vec::len);
            format!("{} {} x{n}", c["type"], c["instance"])
        })
        .collect();
    let code = v.get("code");
    format!("HTTP {} code {code:?} said {said:?} {caps:?}", reply.status)
}

#[test]
#[ignore = "asks the real Govee cloud with this computer's own key"]
fn what_govee_says_about_each_light() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _in = runtime.enter();
    let key = system().value(&GOVEE);
    assert!(!key.is_empty(), "no Govee API key on this computer");
    let cfg = config::load(&config_dir()).expect("config.toml");
    let web = HttpWeb::new(Service::Govee).unwrap();
    let ask = |method: Method, path: &str, body: Option<String>| {
        let headers = [
            ("Govee-API-Key", key.expose()),
            ("Content-Type", "application/json"),
        ];
        let url = format!("{API}{path}");
        // A plain thread, as the scene fetcher's: the door blocks on its runtime.
        std::thread::scope(|s| {
            s.spawn(|| {
                web.call(&WebRequest {
                    method,
                    url: &url,
                    headers: &headers,
                    body: body.as_ref().map(String::as_bytes),
                    max_bytes: 1 << 20,
                    timeout: Duration::from_secs(8),
                })
            })
            .join()
            .unwrap()
        })
    };
    let listed = ask(Method::Get, "/user/devices", None).expect("the device list");
    println!("devices: {}", summary(&listed));
    let listed: Value = serde_json::from_slice(&listed.body).unwrap_or_default();
    let devices = listed["data"].as_array().cloned().unwrap_or_default();
    println!("Govee lists {} devices for this key", devices.len());
    for d in &devices {
        println!("  in the account: sku {} type {}", d["sku"], d["type"]);
    }
    for light in cfg.lights().0.iter().filter(|l| !l.device.is_empty()) {
        let found = devices.iter().find(|d| {
            d["device"]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case(&light.device))
        });
        let Some(found) = found else {
            println!("{}: not in this key's account", light.id);
            continue;
        };
        let same = found["device"].as_str() == Some(light.device.as_str());
        println!("{}: sku {} id written alike {same}", light.id, found["sku"]);
        for path in ["/device/diy-scenes", "/device/scenes"] {
            let body = json!({"requestId": "bureau-check",
                "payload": {"sku": found["sku"], "device": found["device"]}});
            match ask(Method::Post, path, Some(body.to_string())) {
                Ok(r) => println!("  {path}: {}", summary(&r)),
                Err(e) => println!("  {path}: {e:?}"),
            }
        }
    }
}
