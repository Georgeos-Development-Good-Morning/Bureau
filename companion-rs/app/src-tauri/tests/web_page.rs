//! The web page's lock-down: the content security policy and the page itself must stay strict.
//! Parses the shipped files (embedded at build time), so a loosened CSP, a declared window, an
//! inline script or a remote address fails here before anyone runs the app.

use std::collections::BTreeMap;

const CONF: &str = include_str!("../tauri.conf.json");
const INDEX: &str = include_str!("../../dist/index.html");
const APP_JS: &str = include_str!("../../dist/app.js");
const STYLE: &str = include_str!("../../dist/style.css");

fn csp() -> BTreeMap<String, Vec<String>> {
    let conf: serde_json::Value = serde_json::from_str(CONF).unwrap();
    let text = conf["app"]["security"]["csp"]
        .as_str()
        .expect("a CSP string, not null")
        .to_string();
    text.split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            let mut parts = d.split_whitespace();
            let name = parts.next().unwrap().to_string();
            (name, parts.map(str::to_string).collect())
        })
        .collect()
}

#[test]
fn the_csp_is_exactly_the_strict_one() {
    let want: BTreeMap<String, Vec<String>> = [
        ("default-src", vec!["'none'"]),
        ("script-src", vec!["'self'"]),
        ("style-src", vec!["'self'"]),
        ("img-src", vec!["'self'", "data:"]),
        ("connect-src", vec!["ipc:", "http://ipc.localhost"]),
        ("form-action", vec!["'none'"]),
        ("base-uri", vec!["'none'"]),
        ("frame-ancestors", vec!["'none'"]),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.into_iter().map(str::to_string).collect()))
    .collect();
    assert_eq!(
        csp(),
        want,
        "the CSP changed: loosening it needs a decision, not an edit"
    );
}

#[test]
fn nothing_remote_or_unsafe_is_allowed_anywhere_in_the_csp() {
    for (directive, sources) in csp() {
        for s in sources {
            let local = s == "http://ipc.localhost";
            assert!(!s.contains('*'), "{directive}: {s}");
            assert!(!s.contains("unsafe-"), "{directive}: {s}");
            assert!(
                !s.starts_with("blob:") && !s.starts_with("ws"),
                "{directive}: {s}"
            );
            assert!(
                local || !(s.starts_with("http:") || s.starts_with("https:")),
                "{directive}: {s}"
            );
        }
    }
}

#[test]
fn the_prototype_is_frozen_and_no_window_is_declared() {
    let conf: serde_json::Value = serde_json::from_str(CONF).unwrap();
    assert_eq!(conf["app"]["security"]["freezePrototype"], true);
    assert_eq!(
        conf["app"]["windows"],
        serde_json::json!([]),
        "windows are created on demand"
    );
    assert!(
        conf["app"]["security"]
            .get("dangerousDisableAssetCspModification")
            .is_none()
    );
    assert!(conf["app"]["security"].get("devCsp").is_none());
    assert!(conf["build"].get("devUrl").is_none(), "no dev server");
}

#[test]
fn the_page_has_no_inline_script_style_handler_or_remote_address() {
    for (name, text) in [
        ("index.html", INDEX),
        ("app.js", APP_JS),
        ("style.css", STYLE),
    ] {
        assert!(
            !text.contains("http://") && !text.contains("https://"),
            "{name} names a remote address"
        );
    }
    let lower = INDEX.to_lowercase();
    for tag in lower.split("<script").skip(1) {
        let open = tag.split('>').next().unwrap();
        assert!(open.contains("src="), "an inline <script> in index.html");
        assert!(
            tag.split("</script>")
                .next()
                .unwrap()
                .trim_start_matches(|c| c != '>')
                .trim_start_matches('>')
                .trim()
                .is_empty(),
            "script with a body"
        );
    }
    assert!(!lower.contains(" style="), "an inline style attribute");
    assert!(!lower.contains("<style"), "an inline <style>");
    for handler in [
        " onclick=",
        " onload=",
        " onerror=",
        " onsubmit=",
        " oninput=",
        "javascript:",
    ] {
        assert!(!lower.contains(handler), "{handler}");
    }
    for bad in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "eval(",
        "new Function",
        "document.write",
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
    ] {
        assert!(!APP_JS.contains(bad), "app.js uses {bad}");
    }
}
