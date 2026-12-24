//! Govee LAN against a fake light on loopback UDP. Nothing here leaves this computer: the
//! control port, the scan address and the status listener are all 127.0.0.1 sockets of the test.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::lights::LightConfig;
use bureau_providers::govee::{GoveeLan, Ports};
use bureau_providers::govee_cloud::{Scene, SceneCloud, SceneKind};
use bureau_providers::lights::{LightKind, Lights, Unsupported};
use serde_json::{Value, json};

/// A light: records every command it gets, answers `devStatus` and `scan` like Govee does (to
/// the sender's address, on the status listener's port).
struct Fake {
    addr: SocketAddr,
    seen: mpsc::Receiver<Value>,
    listener: Arc<AtomicU16>,
    stop: Arc<AtomicBool>,
}

impl Fake {
    fn new(status: Option<Value>, scan: Option<(&'static str, &'static str)>) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let addr = sock.local_addr().unwrap();
        let (tx, seen) = mpsc::channel();
        let (listener, stop) = (
            Arc::new(AtomicU16::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (l, s) = (listener.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while !s.load(Ordering::Relaxed) {
                let Ok((n, _)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else {
                    continue;
                };
                let cmd = v["msg"]["cmd"].as_str().unwrap_or("").to_string();
                let port = l.load(Ordering::Relaxed);
                let reply = match cmd.as_str() {
                    "devStatus" => status.clone().map(|d| json!({"msg": {"cmd": "devStatus", "data": d}})),
                    "scan" => scan.map(|(device, sku)| {
                        json!({"msg": {"cmd": "scan", "data": {"ip": "1.2.3.4", "device": device, "sku": sku}}})
                    }),
                    _ => None,
                };
                if let (Some(r), true) = (reply, port != 0) {
                    let _ = sock.send_to(r.to_string().as_bytes(), ("127.0.0.1", port));
                }
                let _ = tx.send(v);
            }
        });
        Self {
            addr,
            seen,
            listener,
            stop,
        }
    }

    fn next(&self) -> Value {
        self.seen
            .recv_timeout(Duration::from_secs(3))
            .expect("the fake light heard nothing")
    }

    fn nothing_more(&self) {
        std::thread::sleep(Duration::from_millis(150));
        assert!(self.seen.try_recv().is_err(), "an unexpected packet");
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn ports(fake: &Fake) -> Ports {
    Ports {
        control: fake.addr.port(),
        listen: 0,
        scan: fake.addr, // not multicast: one plain send, to the fake
        poll: Duration::from_millis(60),
    }
}

fn light(id: &str, kind: &str) -> LightConfig {
    LightConfig {
        id: id.into(),
        name: id.into(),
        kind: kind.into(),
        ..LightConfig::default()
    }
}

fn govee_at_ip(id: &str) -> LightConfig {
    LightConfig {
        ip: "127.0.0.1".into(),
        ..light(id, "govee")
    }
}

fn govee_by_device(id: &str, device: &str) -> LightConfig {
    LightConfig {
        device: device.into(),
        ..light(id, "govee")
    }
}

/// Lights over one Govee adapter, which the test also holds (for its listener port).
fn lights(configs: Vec<LightConfig>, fake: &Fake) -> (Lights, Arc<GoveeLan>) {
    let govee = Arc::new(GoveeLan::new(ports(fake)));
    let kinds: Vec<Arc<dyn LightKind>> = vec![
        govee.clone(),
        Arc::new(Unsupported::govee_ble()),
        Arc::new(Unsupported::apple()),
    ];
    (Lights::new(configs, kinds), govee)
}

fn first(l: &Lights) -> Value {
    Value::Object(l.payload())["lights"][0].clone()
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn taps_become_the_packets_govee_expects() {
    let fake = Fake::new(None, None);
    let (l, _g) = lights(vec![govee_at_ip("desk")], &fake);
    for (action, cmd, data) in [
        ("desk:on", "turn", json!({"value": 1})),
        ("desk:off", "turn", json!({"value": 0})),
    ] {
        assert_eq!(l.handle(action, &|| true), Ok(()), "{action}");
        assert_eq!(
            fake.next(),
            json!({"msg": {"cmd": cmd, "data": data}}),
            "{action}"
        );
    }
    // It was just switched off, so a brightness lights it up first; then it is on.
    assert_eq!(l.handle("desk:bri:40", &|| true), Ok(()));
    assert_eq!(
        fake.next(),
        json!({"msg": {"cmd": "turn", "data": {"value": 1}}})
    );
    assert_eq!(
        fake.next(),
        json!({"msg": {"cmd": "brightness", "data": {"value": 40}}})
    );
    assert_eq!(l.handle("desk:bri:0", &|| true), Ok(()));
    assert_eq!(
        fake.next(),
        json!({"msg": {"cmd": "brightness", "data": {"value": 1}}})
    );
    // It is on now, so a colour needs no "turn".
    assert_eq!(l.handle("desk:rgb:FF7A00", &|| true), Ok(()));
    assert_eq!(
        fake.next(),
        json!({"msg": {"cmd": "colorwc", "data": {"color": {"r": 255, "g": 122, "b": 0}, "colorTemInKelvin": 0}}})
    );
    assert_eq!(l.handle("desk:ct:2700", &|| true), Ok(()));
    assert_eq!(
        fake.next(),
        json!({"msg": {"cmd": "colorwc", "data": {"color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": 2700}}})
    );
}

#[test]
fn every_kind_answers_the_board_in_the_same_words() {
    let fake = Fake::new(None, None);
    let configs = vec![
        govee_at_ip("desk"),
        govee_by_device("tv", "AA:BB"), // its address isn't known yet
        LightConfig {
            address: "A4:C1:38:12:34:56".into(),
            ..light("strip", "govee-ble")
        },
        LightConfig {
            on: "x".into(),
            off: "y".into(),
            ..light("bed", "apple")
        },
        light("odd", "shortcuts"),
    ];
    let (l, _g) = lights(configs, &fake);
    assert_eq!(
        l.ids(),
        ["desk", "tv", "strip"],
        "apple is refused here, an unknown kind too"
    );
    let answer = |a: &str| l.handle(a, &|| true).map_err(|e| e.0);
    assert_eq!(answer("desk:run"), Err("failed"));
    assert_eq!(answer("desk:bri:x"), Err("failed"));
    assert_eq!(answer("desk"), Err("failed"));
    assert_eq!(
        answer("desk:scene:s1"),
        Err("not configured"),
        "scenes are cloud: no Govee key, no scenes"
    );
    assert_eq!(answer("tv:on"), Err("not found"));
    assert_eq!(
        answer("tv:dance"),
        Err("not found"),
        "nothing can reach it: said first"
    );
    assert_eq!(answer("strip:on"), Err("not supported"));
    for unknown in ["nope:on", ":on", "", "bed:on", "odd:on"] {
        assert_eq!(answer(unknown), Err("unknown id"), "{unknown:?}");
    }
    fake.nothing_more(); // nothing but the asked-for packets left (none were valid)
}

#[test]
fn the_board_cannot_aim_a_tap_anywhere_but_at_a_configured_light() {
    let fake = Fake::new(None, None);
    let (l, g) = lights(vec![govee_at_ip("desk")], &fake);
    for evil in ["10.0.0.1:on", "127.0.0.1:on", "desk/../x:on", "DESK:on"] {
        assert_eq!(
            l.handle(evil, &|| true).map_err(|e| e.0),
            Err("unknown id"),
            "{evil}"
        );
    }
    assert!(g.ip("10.0.0.1").is_none());
    fake.nothing_more();
}

#[test]
fn the_state_a_light_reports_reaches_the_board() {
    let status = json!({"onOff": 1, "brightness": 80, "color": {"r": 255, "g": 122, "b": 0}, "colorTemInKelvin": 0});
    let fake = Fake::new(Some(status), None);
    let (l, g) = lights(vec![govee_at_ip("desk")], &fake);
    assert_eq!(first(&l)["link"], "searching", "before the first answer");
    assert!(first(&l)["on"].is_null());
    l.start();
    fake.listener
        .store(g.local_port().expect("listener bound"), Ordering::Relaxed);
    wait_for("the light's state", || first(&l)["on"] == json!(true));
    let item = first(&l);
    assert_eq!(item["brightness"], 80);
    assert_eq!(item["color"], "#FF7A00");
    assert!(item.get("link").is_none() && item.get("kelvin").is_none());
    assert_eq!(item["can_color"], true);
    assert_eq!(item["can_on_off"], true);
}

#[test]
fn a_light_found_by_device_id_is_followed_to_its_address() {
    let fake = Fake::new(
        Some(json!({"onOff": 0, "brightness": 30, "colorTemInKelvin": 2700})),
        Some(("1f:80:c5:32:32:36:72:4e", "H6076")), // lower case: compared in one form
    );
    let (l, g) = lights(
        vec![govee_by_device("lamp", "1F:80:C5:32:32:36:72:4E")],
        &fake,
    );
    assert!(g.ip("lamp").is_none());
    assert_eq!(
        l.handle("lamp:on", &|| true).map_err(|e| e.0),
        Err("not found")
    );
    l.start(); // the poll thread scans at once (nothing is known yet)
    fake.listener
        .store(g.local_port().unwrap(), Ordering::Relaxed);
    wait_for("the scan to find the light", || g.ip("lamp").is_some());
    wait_for("its state", || first(&l)["on"] == json!(false));
    let item = first(&l);
    assert_eq!(
        (item["on"].clone(), item["kelvin"].clone()),
        (json!(false), json!(2700))
    );
    assert_eq!(l.handle("lamp:on", &|| true), Ok(()));
}

#[test]
fn a_light_nobody_finds_is_unknown_never_off() {
    // Scan goes to a socket that never answers.
    let silent = Fake::new(None, None);
    let (l, g) = lights(vec![govee_by_device("lamp", "AA:BB:CC")], &silent);
    l.start();
    wait_for("the scan", || silent.seen.try_recv().is_ok());
    let item = first(&l);
    assert!(item["on"].is_null(), "{item}");
    assert!(item.get("brightness").is_none() && item.get("color").is_none());
    assert_eq!(item["link"], "searching");
    // Long after starting: still unknown, now said to be unreachable.
    let later =
        Value::Object(l.payload_at(Instant::now() + Duration::from_secs(60)))["lights"][0].clone();
    assert!(
        later["on"].is_null() && later["link"] == "unreachable",
        "{later}"
    );
    assert!(g.ip("lamp").is_none());
}

#[test]
fn a_status_from_outside_the_home_network_is_ignored() {
    let fake = Fake::new(None, None);
    let (l, g) = lights(vec![govee_at_ip("desk")], &fake);
    let status =
        json!({"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": 50}}}).to_string();
    let now = Instant::now();
    g.received(status.as_bytes(), "8.8.8.8".parse().unwrap(), now); // public
    g.received(status.as_bytes(), "100.66.101.73".parse().unwrap(), now); // a VPN's
    assert!(first(&l)["on"].is_null());
    g.received(status.as_bytes(), "127.0.0.1".parse().unwrap(), now);
    assert_eq!(first(&l)["on"], true);
}

#[test]
fn a_forged_scan_answer_does_not_move_a_light_that_is_answering() {
    let fake = Fake::new(None, None);
    let mut cfg = govee_by_device("lamp", "AA:BB");
    cfg.ip = "127.0.0.1".into();
    let (_l, g) = lights(vec![cfg], &fake);
    let answer = json!({"msg": {"cmd": "scan", "data": {"device": "AA:BB"}}}).to_string();
    let status =
        json!({"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": 5}}}).to_string();
    let (home, evil1, evil2): (std::net::IpAddr, std::net::IpAddr, std::net::IpAddr) = (
        "127.0.0.1".parse().unwrap(),
        "127.0.0.2".parse().unwrap(),
        "127.0.0.3".parse().unwrap(),
    );
    let t0 = Instant::now();
    g.received(status.as_bytes(), home, t0);
    g.received(answer.as_bytes(), evil1, t0 + Duration::from_secs(1));
    assert_eq!(g.ip("lamp"), Some(home), "it is still answering");
    // Silent for longer than STALE: it may move, once.
    let t1 = t0 + Duration::from_secs(30);
    g.received(answer.as_bytes(), evil1, t1);
    assert_eq!(g.ip("lamp"), Some(evil1));
    // A second move within 10 s is refused; later it is allowed.
    g.received(answer.as_bytes(), evil2, t1 + Duration::from_secs(5));
    assert_eq!(g.ip("lamp"), Some(evil1));
    g.received(answer.as_bytes(), evil2, t1 + Duration::from_secs(11));
    assert_eq!(g.ip("lamp"), Some(evil2));
}

#[test]
fn loopback_is_not_a_light_unless_the_scan_itself_goes_to_loopback() {
    let fake = Fake::new(None, None);
    let mut p = ports(&fake);
    p.scan = "239.255.255.250:4001".parse().unwrap(); // production's group; nothing is sent here
    let govee = Arc::new(GoveeLan::new(p));
    let l = Lights::new(
        vec![govee_at_ip("desk")],
        vec![govee.clone() as Arc<dyn LightKind>],
    );
    let status =
        json!({"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": 50}}}).to_string();
    govee.received(
        status.as_bytes(),
        "127.0.0.1".parse().unwrap(),
        Instant::now(),
    );
    assert!(
        first(&l)["on"].is_null(),
        "a program on this computer is no light"
    );
}

#[test]
fn a_scan_answer_moves_a_light_only_to_where_it_came_from() {
    let fake = Fake::new(None, None);
    let (_l, g) = lights(vec![govee_by_device("lamp", "AA:BB")], &fake);
    // The address inside the packet is ignored; a stranger's packet changes nothing.
    let answer = json!({"msg": {"cmd": "scan", "data": {"ip": "127.0.0.1", "device": "AA:BB", "sku": "H1"}}}).to_string();
    g.received(
        answer.as_bytes(),
        "8.8.8.8".parse().unwrap(),
        Instant::now(),
    );
    assert!(g.ip("lamp").is_none());
    g.received(
        answer.as_bytes(),
        "127.0.0.1".parse().unwrap(),
        Instant::now(),
    );
    assert_eq!(g.ip("lamp"), Some("127.0.0.1".parse().unwrap()));
    assert_eq!(
        fake.next()["msg"]["cmd"],
        "devStatus",
        "asked for its state at once"
    );
}

#[test]
fn scans_are_frequent_only_while_a_light_is_missing_or_silent() {
    let fake = Fake::new(None, None);
    let (_l, g) = lights(vec![govee_by_device("lamp", "AA:BB")], &fake);
    let t0 = Instant::now();
    assert!(g.scan_if_due(t0), "first thing");
    assert!(!g.scan_if_due(t0 + Duration::from_secs(5)));
    assert!(
        g.scan_if_due(t0 + Duration::from_secs(16)),
        "missing: every 15 s"
    );
    let answer = json!({"msg": {"cmd": "scan", "data": {"device": "AA:BB"}}}).to_string();
    let t1 = t0 + Duration::from_secs(20);
    g.received(answer.as_bytes(), "127.0.0.1".parse().unwrap(), t1);
    let status =
        json!({"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": 5}}}).to_string();
    g.received(status.as_bytes(), "127.0.0.1".parse().unwrap(), t1);
    assert!(
        !g.scan_if_due(t1 + Duration::from_secs(17)),
        "answering: every 300 s"
    );
    assert!(g.scan_if_due(t1 + Duration::from_secs(320)));
}

#[test]
fn lights_set_up_by_ip_are_never_scanned_for() {
    let fake = Fake::new(None, None);
    let (_l, g) = lights(vec![govee_at_ip("desk")], &fake);
    assert!(!g.scan_if_due(Instant::now()));
}

#[test]
fn every_light_is_an_entry_but_the_board_is_sent_six() {
    let fake = Fake::new(None, None);
    let configs: Vec<_> = (0..8).map(|n| govee_at_ip(&format!("l{n}"))).collect();
    let (l, _g) = lights(configs, &fake);
    assert_eq!(l.ids().len(), 8, "every light is an entry");
    assert_eq!(
        Value::Object(l.payload())["lights"]
            .as_array()
            .unwrap()
            .len(),
        6,
        "the board is sent six"
    );
    assert_eq!(
        l.handle("l9:on", &|| true).map_err(|e| e.0),
        Err("unknown id")
    );
    assert_eq!(l.handle("l5:on", &|| true), Ok(()));
}

#[test]
fn a_bluetooth_light_is_listed_unreachable_and_not_supported() {
    let fake = Fake::new(None, None);
    let configs = vec![LightConfig {
        address: "A4:C1:38:12:34:56".into(),
        ..light("strip", "govee-ble")
    }];
    let (l, _g) = lights(configs, &fake);
    let item = first(&l);
    assert!(item["on"].is_null());
    assert_eq!(
        (item["via"].clone(), item["link"].clone()),
        (json!("bluetooth"), json!("unreachable"))
    );
    assert_eq!(
        l.handle("strip:on", &|| true).map_err(|e| e.0),
        Err("not supported")
    );
}

/// PROTOCOL.md `lights`, as the Python mock board checks it (the parts this build can send).
fn problems(data: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let lights = data["lights"].as_array().expect("a list");
    if lights.len() > 6 {
        out.push("more than 6 lights".into());
    }
    for (n, l) in lights.iter().enumerate() {
        let id = l["id"].as_str().unwrap_or("");
        if id.is_empty() || !bureau_core::board_slots::takes_id(id) {
            out.push(format!("lights[{n}].id"));
        }
        if l["kind"] != "light" {
            out.push(format!("lights[{n}].kind"));
        }
        if !(l["on"].is_null() || l["on"].is_boolean()) {
            out.push(format!("lights[{n}].on"));
        }
        if let Some(b) = l.get("brightness")
            && !b.as_u64().is_some_and(|b| b <= 100)
        {
            out.push(format!("lights[{n}].brightness"));
        }
        if let Some(c) = l.get("color")
            && !c.as_str().is_some_and(|c| {
                c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            out.push(format!("lights[{n}].color"));
        }
        if let Some(k) = l.get("kelvin")
            && !k.as_u64().is_some_and(|k| (2000..=9000).contains(&k))
        {
            out.push(format!("lights[{n}].kelvin"));
        }
        if l.get("color").is_some() && l.get("kelvin").is_some() {
            out.push(format!("lights[{n}]: colour and white"));
        }
        if let Some(link) = l.get("link")
            && !(["searching", "unreachable"].contains(&link.as_str().unwrap_or(""))
                && l["on"].is_null())
        {
            out.push(format!("lights[{n}].link"));
        }
    }
    out
}

#[test]
fn the_lights_message_follows_the_protocol_and_the_fixtures() {
    let fake = Fake::new(None, None);
    let configs = vec![
        govee_at_ip("desk"),
        govee_by_device("lamp", "AA:BB"),
        LightConfig {
            address: "A4:C1:38:12:34:56".into(),
            ..light("strip", "govee-ble")
        },
    ];
    let (l, g) = lights(configs, &fake);
    // Give "desk" a known state, "lamp" none, "strip" (Bluetooth: unreachable
    // or searching, never found, never on) has nothing known yet.
    let status = json!({"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": 0, "colorTemInKelvin": 12000, "color": {"r": 1, "g": 2, "b": 3}}}});
    g.received(
        status.to_string().as_bytes(),
        "127.0.0.1".parse().unwrap(),
        Instant::now(),
    );
    let msg = bureau_core::protocol::Message::new("lights", l.payload());
    let again = bureau_core::protocol::Message::decode(&msg.encode()).unwrap();
    assert_eq!(again, msg, "the message round trips");
    let data = Value::Object(msg.data.clone());
    assert_eq!(problems(&data), Vec::<String>::new(), "{data}");
    assert_eq!(
        data["lights"][0]["color"], "#010203",
        "an out-of-range white falls back to the colour"
    );

    // No key the fixtures (written by the Python companion) don't use: no invented fields.
    let dir = bureau_core::manifest_dir!().join("../../../protocol/fixtures/lights");
    let mut known = std::collections::BTreeSet::new();
    for f in std::fs::read_dir(dir).unwrap() {
        let m = bureau_core::protocol::Message::decode(
            &std::fs::read_to_string(f.unwrap().path()).unwrap(),
        )
        .unwrap();
        for item in m.data["lights"].as_array().unwrap() {
            known.extend(item.as_object().unwrap().keys().cloned());
        }
    }
    for item in data["lights"].as_array().unwrap() {
        for key in item.as_object().unwrap().keys() {
            assert!(known.contains(key), "{key} is in no fixture");
        }
    }
}

#[test]
fn no_lights_is_an_empty_list_in_the_fixtures_shape() {
    let l = Lights::new(Vec::new(), Vec::new());
    assert_eq!(Value::Object(l.payload()), json!({"lights": []}));
    assert!(l.is_empty());
}

#[test]
fn a_scan_never_reshuffles_the_lights() {
    // The message lists lights in config order; finding addresses, in any order, doesn't move one.
    let fake = Fake::new(None, None);
    let configs = vec![
        govee_by_device("c", "CC:01"),
        govee_by_device("a", "AA:01"),
        govee_by_device("b", "BB:01"),
    ];
    let (l, g) = lights(configs, &fake);
    let ids = |l: &Lights| -> Vec<String> {
        Value::Object(l.payload())["lights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&l), ["c", "a", "b"]);
    for device in ["BB:01", "CC:01", "AA:01"] {
        let answer = json!({"msg": {"cmd": "scan", "data": {"device": device}}}).to_string();
        g.received(
            answer.as_bytes(),
            "127.0.0.1".parse().unwrap(),
            Instant::now(),
        );
        assert_eq!(ids(&l), ["c", "a", "b"], "after {device} answered");
    }
}

// ---- bureau govee-scan ------------------------------------------------------------------------

fn free_udp_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn a_scan_lists_the_lights_that_answer_once_each() {
    let fake = Fake::new(None, Some(("1f:80:c5:32:32:36:72:4e", "H6008")));
    let listen = free_udp_port();
    fake.listener.store(listen, Ordering::Relaxed);
    let ports = Ports {
        listen,
        ..ports(&fake)
    };
    let found = bureau_providers::govee::scan_lan(&ports, Duration::from_millis(600)).unwrap();
    assert_eq!(found.sent, 1);
    assert_eq!(found.lights.len(), 1, "{:?}", found.lights);
    let light = &found.lights[0];
    assert_eq!(light.device, "1F:80:C5:32:32:36:72:4E");
    assert_eq!(light.model, "H6008");
    assert_eq!(light.ip, "127.0.0.1".parse::<std::net::IpAddr>().unwrap());
    let scan = fake.next();
    assert_eq!(scan["msg"]["cmd"], "scan");
}

#[test]
fn a_scan_keeps_a_bounded_number_of_lights_however_many_answer() {
    let fake = Fake::new(None, None);
    let listen = free_udp_port();
    fake.listener.store(listen, Ordering::Relaxed);
    let ports = Ports {
        listen,
        ..ports(&fake)
    };
    let sender = std::thread::spawn(move || {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        for n in 0..200 {
            let m = json!({"msg": {"cmd": "scan", "data": {"device": format!("AA:{n:02}"), "sku": "H"}}});
            let _ = sock.send_to(m.to_string().as_bytes(), ("127.0.0.1", listen));
        }
    });
    let found = bureau_providers::govee::scan_lan(&ports, Duration::from_millis(800)).unwrap();
    sender.join().unwrap();
    assert!(!found.lights.is_empty());
    assert!(found.lights.len() <= bureau_providers::govee::MAX_FOUND);
}

#[test]
fn a_scan_with_no_answer_finds_nothing_and_says_it_was_sent() {
    let fake = Fake::new(None, None);
    let listen = free_udp_port();
    fake.listener.store(listen, Ordering::Relaxed);
    let ports = Ports {
        listen,
        ..ports(&fake)
    };
    let found = bureau_providers::govee::scan_lan(&ports, Duration::from_millis(300)).unwrap();
    assert!(found.lights.is_empty());
    assert_eq!(found.sent, 1);
}

#[test]
fn a_scan_cannot_share_the_status_port_with_a_running_companion() {
    let fake = Fake::new(None, None);
    // Whoever holds the port first (the companion's listener) keeps it to itself.
    let holder = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .unwrap();
    holder
        .bind(&SocketAddr::from(([0, 0, 0, 0], 0)).into())
        .unwrap();
    let taken = holder.local_addr().unwrap().as_socket().unwrap().port();
    let ports = Ports {
        listen: taken,
        ..ports(&fake)
    };
    let e = bureau_providers::govee::scan_lan(&ports, Duration::from_millis(100)).unwrap_err();
    assert!(
        matches!(
            e.kind(),
            std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
        ),
        "{e:?}"
    );
}

/// Govee's cloud with twelve scenes whose names are 64 emoji-heavy characters each.
struct LongNames;

impl SceneCloud for LongNames {
    fn scenes(
        &self,
        _sku: &str,
        _device: &str,
    ) -> Result<Vec<Scene>, bureau_providers::web::Failure> {
        Ok((0..12)
            .map(|k| Scene {
                name: format!("{k:02}{}", "\u{1F305}".repeat(62)),
                kind: SceneKind::Light,
                value: json!(k),
            })
            .collect())
    }

    fn run_scene(&self, _: &str, _: &str, _: &Scene) -> Result<(), ActionError> {
        Ok(())
    }
}

/// The fullest `lights` message the board can be sent: 6 lights on the board with 8 scenes each
/// of the longest names Govee can give, and the Edit list's 16 entries with long names. The board
/// takes a text frame of 16 KB; over that, the Lights tab would get nothing at all.
#[test]
fn the_fullest_lights_frame_fits_what_the_board_takes() {
    let fake = Fake::new(None, None);
    let govee = Arc::new(GoveeLan::with_cloud(
        ports(&fake),
        Some(Arc::new(LongNames)),
    ));
    let kinds: Vec<Arc<dyn LightKind>> = vec![
        govee.clone(),
        Arc::new(Unsupported::govee_ble()),
        Arc::new(Unsupported::apple()),
    ];
    let configs: Vec<LightConfig> = (0..16)
        .map(|k| LightConfig {
            name: "\u{1F305}".repeat(40),
            device: format!("AA:{k:02X}"),
            sku: "H6008".into(),
            ip: "127.0.0.1".into(),
            ..light(&format!("light-number-{k:02}"), "govee")
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let l = Lights::with_layout(configs, kinds, None, Some(dir.path().join("config.toml")));
    govee.fetch_scenes(Instant::now());

    let payload = l.payload();
    let shown = payload["lights"].as_array().unwrap();
    assert_eq!(shown.len(), 6);
    for item in shown {
        let scenes = item["scenes"].as_array().expect("scenes");
        assert_eq!(scenes.len(), 8);
        for s in scenes {
            assert!(s["name"].as_str().unwrap().len() <= 23, "{s}");
            assert!(s["id"].as_str().unwrap().len() <= 7, "{s}");
        }
    }
    assert_eq!(payload["all"].as_array().unwrap().len(), 16);
    let frame = bureau_core::protocol::Message::new("lights", payload).encode();
    assert!(
        frame.len() <= bureau_core::protocol::MAX_TEXT_FRAME,
        "{} bytes",
        frame.len()
    );
}
