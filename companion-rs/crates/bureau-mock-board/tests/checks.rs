//! Each message type's check has teeth: one good payload and the wrong ones, per PROTOCOL.md.
//! Fast and deterministic (no sockets). The wrong values are written here by hand, not taken from
//! the companion, so a mistake on both sides has to be the same mistake twice.

use bureau_mock_board::checks::{board_can_send_id, check_for};
use serde_json::{Value, json};

fn problems(kind: &str, data: Value) -> Vec<String> {
    check_for(kind).expect("a check for this type")(data.as_object().expect("an object"))
}

fn rep(v: Value, n: usize) -> Value {
    Value::Array(vec![v; n])
}

#[track_caller]
fn good(kind: &str, data: Value) {
    let p = problems(kind, data.clone());
    assert!(p.is_empty(), "{kind} {data}: {p:?}");
}

#[track_caller]
fn bad(kind: &str, data: Value, about: &str) {
    let p = problems(kind, data.clone());
    assert!(
        p.iter().any(|m| m.contains(about)),
        "{kind} {data}: wanted a problem about {about:?}, got {p:?}"
    );
}

#[test]
fn an_unknown_type_has_no_check() {
    assert!(check_for("weather").is_none());
}

#[test]
fn ids_the_board_can_send_back() {
    assert!(board_can_send_id("vscode"));
    assert!(board_can_send_id(&"x".repeat(23)));
    assert!(!board_can_send_id(&"x".repeat(24)));
    assert!(!board_can_send_id("tab\tbed"));
    assert!(!board_can_send_id("del\u{7f}"));
    assert!(board_can_send_id(&"é".repeat(11)), "22 bytes");
    assert!(!board_can_send_id(&"é".repeat(12)), "24 bytes");
}

#[test]
fn stats() {
    good("stats", json!({}));
    good(
        "stats",
        json!({"cpu": {"load": 12.5, "temp": 61}, "ram": {"used_mb": 1, "total_mb": 2}}),
    );
    good(
        "stats",
        json!({"cpu": {"load": null, "temp": null}, "gpu": null}),
    );
    bad("stats", json!({"cpu": {"load": 140}}), "'cpu.load'");
    bad("stats", json!({"cpu": {"load": "23"}}), "'cpu.load'");
    bad("stats", json!({"cpu": {"temp": -101}}), "'cpu.temp'");
    bad("stats", json!({"ram": [1, 2]}), "'ram' must be an object");
    bad("stats", json!({"net": {"up_kbps": -1}}), "'net.up_kbps'");
    bad(
        "stats",
        json!({"disk": {"used_gb": true}}),
        "'disk.used_gb'",
    );
}

#[test]
fn media() {
    good("media", json!({"playing": false}));
    good(
        "media",
        json!({"playing": true, "title": "T", "duration_s": 214, "can_seek": true,
               "volume": 40, "can_volume": true, "accent": "#1EBF57"}),
    );
    bad("media", json!({}), "'playing'");
    bad("media", json!({"playing": 1}), "'playing'");
    bad(
        "media",
        json!({"playing": true, "can_seek": true}),
        "'can_seek' needs",
    );
    bad(
        "media",
        json!({"playing": true, "title": "T", "can_seek": true, "duration_s": 0}),
        "'can_seek' needs",
    );
    bad("media", json!({"playing": true, "volume": 101}), "'volume'");
    bad("media", json!({"playing": true, "volume": 5.5}), "'volume'");
    bad(
        "media",
        json!({"playing": true, "can_volume": true}),
        "'can_volume' sent without",
    );
    bad(
        "media",
        json!({"playing": true, "title": "T", "accent": "1EBF57"}),
        "'accent'",
    );
    bad(
        "media",
        json!({"playing": true, "title": "T", "accent": "#1EBF5"}),
        "'accent'",
    );
    bad(
        "media",
        json!({"playing": true, "accent": "#1EBF57"}),
        "without a track",
    );
}

#[test]
fn lyrics() {
    good("lyrics", json!({"line": ""}));
    good("lyrics", json!({"line": "la", "next": "la la"}));
    bad("lyrics", json!({}), "'line' is missing");
    bad("lyrics", json!({"line": 3}), "'line' must be a string");
    bad(
        "lyrics",
        json!({"line": "x", "next": null}),
        "'next' must be a string",
    );
    bad("lyrics", json!({"line": "x".repeat(151)}), "over 150 bytes");
    good("lyrics", json!({"line": "x".repeat(150)}));
}

#[test]
fn config() {
    good("config", json!({}));
    good(
        "config",
        json!({"shortcuts": [{"id": "vscode", "label": "Code", "icon": "code"}]}),
    );
    bad(
        "config",
        json!({"shortcuts": {}}),
        "'shortcuts' must be a list",
    );
    bad(
        "config",
        json!({"shortcuts": [{"label": "No id"}]}),
        "needs an 'id'",
    );
    bad(
        "config",
        json!({"shortcuts": [{"id": "x".repeat(24)}]}),
        "can't send back",
    );
    bad(
        "config",
        json!({"shortcuts": [{"id": "tab\tbed"}]}),
        "can't send back",
    );
    bad(
        "config",
        json!({"shortcuts": [{"id": "a", "label": 1}]}),
        ".label must be a string",
    );
}

#[test]
fn transit() {
    good("transit", json!({}));
    good("transit", json!({"age_s": 130}));
    bad(
        "transit",
        json!({"age_s": -1}),
        "'age_s' must be a whole number",
    );
    bad(
        "transit",
        json!({"age_s": 1.5}),
        "'age_s' must be a whole number",
    );
    good(
        "transit",
        json!({"lines": [{"id": "1", "status": "alert", "text": "Delay"}],
               "departures": [{"route": "24", "label": "Est", "minutes": [3, 12]}]}),
    );
    bad(
        "transit",
        json!({"lines": [{"id": "1", "status": "late"}]}),
        "status unknown",
    );
    bad("transit", json!({"lines": "x"}), "'lines' must be a list");
    bad(
        "transit",
        json!({"lines": [{"status": "normal"}]}),
        "needs an 'id'",
    );
    bad(
        "transit",
        json!({"departures": [{"route": "24", "minutes": [12, 3]}]}),
        "soonest first",
    );
    bad(
        "transit",
        json!({"departures": [{"route": "24", "minutes": [1, 2, 3, 4]}]}),
        "up to 3",
    );
    bad(
        "transit",
        json!({"departures": [{"route": "24", "minutes": [1.5]}]}),
        "up to 3",
    );
    let seven: Vec<Value> = (0..7).map(|n| json!({"route": n.to_string()})).collect();
    bad(
        "transit",
        json!({"departures": seven}),
        "at most 6 departures",
    );
}

#[test]
fn github() {
    good("github", json!({}));
    good(
        "github",
        json!({"user": "u", "total": 10, "streak": 2, "weeks": ["0123401", "01"],
               "counts": {"prs": 1, "reviews": null, "issues": 0},
               "ci": [{"repo": "app", "status": "success"}],
               "repos": [{"id": "bu", "name": "bureau", "prs_need_you": 2,
                          "ci": {"main": "success", "branch": "running", "branch_name": "fix"},
                          "prs": [{"id": "pr:1", "title": "T", "number": 4, "ci": "failure", "review": "draft"}],
                          "labels": {"open": 3, "triage": true},
                          "firmware": {"latest": "0.3.17"}}],
               "minutes": {"github": {"used": 1, "included": 2000}}}),
    );
    bad("github", json!({"weeks": ["0123456"]}), "weeks[0]");
    bad(
        "github",
        json!({"weeks": rep(json!("012345"), 21)}),
        "at most 20",
    );
    bad(
        "github",
        json!({"ci": [{"repo": "app", "status": "green"}]}),
        "ci[0].status unknown",
    );
    bad(
        "github",
        json!({"ci": [{"status": "success"}]}),
        "needs a 'repo'",
    );
    bad("github", json!({"counts": {"prs": -1}}), "'counts.prs'");
    bad("github", json!({"total": -1}), "'total'");
    bad("github", json!({"user": 5}), "'user' must be a string");
    bad(
        "github",
        json!({"repos": [{"id": "toolongid", "name": "x"}]}),
        ".id must be 1-7",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": ""}]}),
        ".name must be text",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": "x", "prs_need_you": 1_000_000_001u64}]}),
        "prs_need_you",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": "x", "ci": {"main": "red"}}]}),
        "ci.main unknown",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": "x", "prs": [{"id": "a", "review": "meh"}]}]}),
        ".review unknown",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": "x", "labels": {"triage": 1}}]}),
        "labels.triage",
    );
    bad(
        "github",
        json!({"repos": [{"id": "a", "name": "x", "firmware": {"board": "1"}}]}),
        ".firmware needs",
    );
    bad(
        "github",
        json!({"minutes": {"gitlab": {}}}),
        "'minutes' must be an object with 'github'",
    );
    bad(
        "github",
        json!({"minutes": {"github": {"used": -1}}}),
        "minutes.github.used",
    );
    let seven: Vec<Value> = (0..7)
        .map(|n| json!({"id": n.to_string(), "name": "x"}))
        .collect();
    bad("github", json!({"repos": seven}), "at most 6");
}

#[test]
fn lights() {
    good("lights", json!({"lights": []}));
    good(
        "lights",
        json!({"lights": [{"id": "desk", "kind": "light", "on": true, "brightness": 80,
                           "can_on_off": true, "can_color": true, "color": "#FF8800",
                           "scenes": [{"id": "s1", "name": "Warm"}], "via": "bluetooth"}]}),
    );
    good(
        "lights",
        json!({"lights": [{"id": "lamp", "kind": "light", "on": null, "link": "searching"}]}),
    );
    good(
        "lights",
        json!({"lights": [{"id": "movie", "kind": "scene"}]}),
    );
    bad("lights", json!({}), "'lights' must be a list");
    bad(
        "lights",
        json!({"lights": [{"kind": "light"}]}),
        "needs an 'id'",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "x".repeat(24)}]}),
        "one the board drops",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "on": "yes"}]}),
        ".on must be",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "brightness": 101}]}),
        ".brightness",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "color": "red"}]}),
        ".color must be",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "kelvin": 1000}]}),
        ".kelvin",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "color": "#000000", "kelvin": 3000}]}),
        "not both",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "link": "gone", "on": null}]}),
        ".link unknown",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "link": "searching", "on": true}]}),
        "goes with on: null",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a", "scenes": [{"id": "toolongid", "name": "n"}]}]}),
        ".scenes[0]",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "s", "kind": "scene", "on": true}]}),
        "is a scene",
    );
    let seven: Vec<Value> = (0..7).map(|n| json!({"id": n.to_string()})).collect();
    bad("lights", json!({"lights": seven}), "at most 6 lights");
}

#[test]
fn light_groups() {
    let group = |g: Value, on: Value, extra: Value| {
        let mut l = json!({"id": "living", "kind": "light", "on": on, "group": g});
        for (k, v) in extra.as_object().unwrap() {
            l[k] = v.clone();
        }
        json!({"lights": [l]})
    };
    good(
        "lights",
        group(
            json!({"count": 2, "on": 1, "missing": 0}),
            json!(true),
            json!({}),
        ),
    );
    good(
        "lights",
        group(
            json!({"count": 2, "on": 0, "missing": 0}),
            json!(false),
            json!({}),
        ),
    );
    good(
        "lights",
        group(
            json!({"count": 2, "on": 0, "missing": 2}),
            json!(null),
            json!({"link": "unreachable"}),
        ),
    );
    bad(
        "lights",
        group(json!("x"), json!(true), json!({})),
        "group must be an object",
    );
    bad(
        "lights",
        group(json!({"count": 2}), json!(true), json!({})),
        "group needs integer",
    );
    bad(
        "lights",
        group(
            json!({"count": 9, "on": 0, "missing": 0}),
            json!(false),
            json!({}),
        ),
        "count must be 1-8",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 3, "missing": 0}),
            json!(true),
            json!({}),
        ),
        "must be 0 to count",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 1, "missing": 0}),
            json!(true),
            json!({"via": "bluetooth"}),
        ),
        "no scenes or via",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 2, "missing": 1}),
            json!(true),
            json!({}),
        ),
        "on + missing is more than count",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 0, "missing": 2}),
            json!(false),
            json!({}),
        ),
        "no member answers",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 0, "missing": 0}),
            json!(true),
            json!({}),
        ),
        "on is true but group.on is 0",
    );
    bad(
        "lights",
        group(
            json!({"count": 2, "on": 1, "missing": 0}),
            json!(false),
            json!({}),
        ),
        "on is false but group.on is not 0",
    );
}

#[test]
fn lights_and_all_agree() {
    let entry = |id: &str, hidden: bool, group: bool| json!({"id": id, "name": id, "hidden": hidden, "group": group});
    good(
        "lights",
        json!({"lights": [{"id": "a"}], "all": [entry("a", false, false), entry("b", true, false)]}),
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a"}], "all": [entry("b", false, false)]}),
        "'all' must list it",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a"}], "all": [entry("a", true, false)]}),
        "'all' must list it",
    );
    bad(
        "lights",
        json!({"lights": [{"id": "a"}], "all": [entry("a", false, true)]}),
        "disagree on whether",
    );
    bad(
        "lights",
        json!({"lights": [], "all": [entry("a", true, false), entry("a", true, false)]}),
        "twice",
    );
    bad(
        "lights",
        json!({"lights": [], "all": {}}),
        "'all' must be a list",
    );
    bad(
        "lights",
        json!({"lights": [], "all": [{"name": "x"}]}),
        "needs an 'id'",
    );
    bad(
        "lights",
        json!({"lights": [], "all": [{"id": "a", "name": 1, "hidden": true, "group": false}]}),
        ".name must be a string",
    );
    bad(
        "lights",
        json!({"lights": [], "all": [{"id": "a", "name": "a", "hidden": "no", "group": false}]}),
        ".hidden must be",
    );
    let seventeen: Vec<Value> = (0..17)
        .map(|n| entry(&n.to_string(), true, false))
        .collect();
    bad(
        "lights",
        json!({"lights": [], "all": seventeen}),
        "at most 16 entries",
    );
    bad(
        "lights",
        json!({"lights": [], "all": [entry(&"x".repeat(24), true, false)]}),
        "one the board drops",
    );
}

#[test]
fn countdowns() {
    good("countdowns", json!({"events": []}));
    good(
        "countdowns",
        json!({"events": [{"title": "Trip", "days": 0, "date": "2026-12-05"},
                          {"title": "Party", "days": 9, "date": "2026-12-14"}]}),
    );
    bad("countdowns", json!({}), "'events' must be a list");
    bad(
        "countdowns",
        json!({"events": [{"title": "Trip", "days": 3, "date": "3 Dec"}]}),
        "'YYYY-MM-DD'",
    );
    bad(
        "countdowns",
        json!({"events": [{"title": "Past", "days": -1, "date": "2026-12-01"}]}),
        "0 or more",
    );
    bad(
        "countdowns",
        json!({"events": [{"title": "T", "days": 1.5, "date": "2026-12-01"}]}),
        "0 or more",
    );
    bad(
        "countdowns",
        json!({"events": [{"days": 1, "date": "2026-12-01"}]}),
        "needs a 'title'",
    );
    bad(
        "countdowns",
        json!({"events": [{"title": "b", "days": 5, "date": "2026-12-04"}, {"title": "a", "days": 1, "date": "2026-11-30"}]}),
        "soonest first",
    );
    let seven: Vec<Value> = (0..7)
        .map(|n| json!({"title": "t", "days": n, "date": "2026-12-01"}))
        .collect();
    bad("countdowns", json!({"events": seven}), "at most 6 events");
}

#[test]
fn uptime() {
    good("uptime", json!({"sites": []}));
    good(
        "uptime",
        json!({"sites": [{"name": "a", "up": true, "state": "up"}, {"name": "b", "up": false, "state": "error"},
                         {"name": "c", "up": false}]}),
    );
    bad("uptime", json!({}), "'sites' must be a list");
    bad("uptime", json!({"sites": [{"up": true}]}), "needs a 'name'");
    bad(
        "uptime",
        json!({"sites": [{"name": "a"}]}),
        ".up must be true or false",
    );
    bad(
        "uptime",
        json!({"sites": [{"name": "a", "up": true, "state": "sideways"}]}),
        "state unknown",
    );
    bad(
        "uptime",
        json!({"sites": [{"name": "a", "up": true, "state": "down"}]}),
        "exactly when state is 'up'",
    );
    bad(
        "uptime",
        json!({"sites": [{"name": "a", "up": false, "state": "up"}]}),
        "exactly when state is 'up'",
    );
    let seven: Vec<Value> = (0..7).map(|_| json!({"name": "a", "up": true})).collect();
    bad("uptime", json!({"sites": seven}), "at most 6 sites");
}

#[test]
fn claude() {
    good("claude", json!({}));
    good(
        "claude",
        json!({"usage": {"five_hour": {"pct": 12, "resets_in_s": 600, "eta_s": 100},
                         "seven_day": {"pct": 50.5, "lasts": true},
                         "seven_day_model": {"pct": 3, "label": "Opus"}, "age_s": 4},
               "tokens": {"days": [0, 1, 2, 3, 4, 5, 6], "models": [{"name": "Opus", "tokens": 9}]},
               "sessions": [{"id": "3f2a91c0", "project": "bureau", "agent": "claude",
                             "state": "permission", "detail": "Bash", "age_s": 3, "can_show": true},
                            {"id": "00000001", "state": "done"}]}),
    );
    good("claude", json!({"usage": null, "sessions": []}));
    bad(
        "claude",
        json!({"usage": 5}),
        "'usage' must be an object or null",
    );
    bad(
        "claude",
        json!({"usage": {"five_hour": 5}}),
        "must be an object",
    );
    bad(
        "claude",
        json!({"usage": {"five_hour": {"pct": 101}}}),
        "'usage.five_hour.pct'",
    );
    bad(
        "claude",
        json!({"usage": {"five_hour": {"resets_in_s": -1}}}),
        "resets_in_s",
    );
    bad(
        "claude",
        json!({"usage": {"five_hour": {"eta_s": 5, "lasts": true}}}),
        "eta_s",
    );
    bad(
        "claude",
        json!({"usage": {"five_hour": {"lasts": false}}}),
        "only ever true",
    );
    bad(
        "claude",
        json!({"usage": {"seven_day_model": {"label": "Opus", "eta_s": 1}}}),
        "no pace forecast",
    );
    bad(
        "claude",
        json!({"usage": {"seven_day_model": {"pct": 1}}}),
        "seven_day_model.label",
    );
    bad("claude", json!({"usage": {"age_s": -3}}), "'usage.age_s'");
    bad("claude", json!({"tokens": 4}), "'tokens' must be an object");
    bad(
        "claude",
        json!({"tokens": {"days": [1, 2]}}),
        "'tokens.days'",
    );
    bad(
        "claude",
        json!({"tokens": {"days": rep(json!(0), 7), "models": 1}}),
        "'tokens.models'",
    );
    bad(
        "claude",
        json!({"tokens": {"days": rep(json!(0), 7), "models": [{"name": "", "tokens": 1}]}}),
        "tokens.models[0]",
    );
    bad(
        "claude",
        json!({"sessions": {}}),
        "'sessions' must be a list",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "XYZ", "state": "done"}]}),
        "8 lower-case hex",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "asleep"}]}),
        "state unknown",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "working", "detail": "Bash"}]}),
        "only a tool name",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "done", "can_show": false}]}),
        "only ever true",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "done", "agent": ""}]}),
        ".agent must be",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "done", "age_s": -1}]}),
        ".age_s",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0", "state": "done"}, {"id": "3f2a91c1", "state": "permission"}]}),
        "most urgent first",
    );
    let five: Vec<Value> = (0..5)
        .map(|n| json!({"id": format!("0000000{n}"), "state": "done"}))
        .collect();
    bad("claude", json!({"sessions": five}), "at most 4 sessions");
}

#[test]
fn action_result() {
    good(
        "action_result",
        json!({"id": "vscode", "kind": "shortcut", "ok": true}),
    );
    good(
        "action_result",
        json!({"id": "desk", "kind": "light", "ok": false, "error": "unreachable"}),
    );
    bad(
        "action_result",
        json!({"kind": "light", "ok": true}),
        "'id' must be",
    );
    bad(
        "action_result",
        json!({"id": "a", "kind": "toaster", "ok": true}),
        "'kind' must be one of",
    );
    bad(
        "action_result",
        json!({"id": "a", "kind": "light"}),
        "'ok' must be",
    );
    bad(
        "action_result",
        json!({"id": "a", "kind": "light", "ok": false, "error": 5}),
        "'error' must be a string",
    );
    bad(
        "action_result",
        json!({"id": "a", "kind": "light", "ok": false, "error": "x".repeat(41)}),
        "at most 40",
    );
    bad(
        "action_result",
        json!({"id": "a", "kind": "light", "ok": true, "error": "boom"}),
        "only goes with ok: false",
    );
}

/// Where the Python board is looser than PROTOCOL.md: a Python regex `$` also matches before a
/// trailing newline, `\d` matches any Unicode digit, and its integers have no size limit. The
/// parity test cannot see these (its damaged copies never contain them); the Rust checks follow
/// PROTOCOL.md: `#RRGGBB`, 8 lower-case hex characters and `YYYY-MM-DD` mean exactly that.
/// (The last two cases are exact in Python too; they are here for the same reason.)
#[test]
fn text_shapes_are_exact() {
    bad(
        "media",
        json!({"playing": true, "title": "T", "accent": "#1EBF57\n"}),
        "'accent'",
    );
    bad(
        "claude",
        json!({"sessions": [{"id": "3f2a91c0\n", "state": "done"}]}),
        "8 lower-case hex",
    );
    bad(
        "countdowns",
        json!({"events": [{"title": "T", "days": 1, "date": "\u{662}\u{660}26-12-05"}]}),
        "'YYYY-MM-DD'",
    );
    bad("github", json!({"weeks": ["01234\n"]}), "weeks[0]");
    bad(
        "lights",
        json!({"lights": [{"id": "a", "color": "#00FF00\n"}]}),
        ".color must be",
    );
}
