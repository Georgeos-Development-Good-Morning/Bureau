//! No command can return a secret: every `#[tauri::command]` in commands.rs returns
//! `Result<T, String>` where T is one of the sealed reply types of `bureau_core::status`
//! (none of which holds a secret, see its tests), and the commands are exactly the five that
//! build.rs and capabilities/settings.json name.

const COMMANDS_RS: &str = include_str!("../src/commands.rs");
const BUILD_RS: &str = include_str!("../build.rs");
const CAPABILITY: &str = include_str!("../capabilities/settings.json");
const LIB_RS: &str = include_str!("../src/lib.rs");

const EXPECTED: [&str; 5] = [
    "get_status",
    "get_settings",
    "set_setting",
    "check_update_now",
    "set_secret",
];

/// (name, return type) of each command in the file's text.
fn commands() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = COMMANDS_RS.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim() != "#[tauri::command]" {
            continue;
        }
        // the signature, to its opening brace (it may span lines)
        let mut sig = String::new();
        for l in lines.by_ref() {
            sig.push_str(l.trim());
            sig.push(' ');
            if l.trim_end().ends_with('{') {
                break;
            }
        }
        let name = sig
            .split("fn ")
            .nth(1)
            .and_then(|r| r.split('(').next())
            .unwrap()
            .trim()
            .to_string();
        let ret = sig
            .rsplit("->")
            .next()
            .unwrap()
            .trim()
            .trim_end_matches('{')
            .trim()
            .to_string();
        out.push((name, ret));
    }
    out
}

#[test]
fn every_command_returns_a_reply_type_or_nothing_secret() {
    let cmds = commands();
    assert_eq!(
        cmds.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        EXPECTED,
        "the command list is fixed"
    );
    for (name, ret) in &cmds {
        let inner = ret
            .strip_prefix("Result<")
            .and_then(|r| r.strip_suffix(", String>"))
            .unwrap_or_else(|| panic!("{name} returns {ret}: not Result<_, String>"));
        assert!(
            bureau_core::status::REPLY_TYPES.contains(&inner),
            "{name} returns {inner}, which is not a reply type"
        );
        assert!(
            !ret.contains("Redacted") && !ret.contains("Token") && !ret.contains("Value"),
            "{name}: {ret}"
        );
    }
}

#[test]
fn only_set_secret_takes_a_secret_and_it_takes_it_redacted() {
    let cmds_text = COMMANDS_RS;
    let secret_sig = cmds_text
        .split("pub async fn set_secret")
        .nth(1)
        .unwrap()
        .split('{')
        .next()
        .unwrap();
    assert!(secret_sig.contains("Redacted<String>"));
    // no other command has a `value: String` that could be a secret printed by a derive
    for (name, _) in commands().iter().filter(|(n, _)| n != "set_secret") {
        let sig = cmds_text
            .split(&format!("pub async fn {name}"))
            .nth(1)
            .unwrap()
            .split('{')
            .next()
            .unwrap();
        assert!(!sig.contains("Redacted"), "{name}");
    }
}

#[test]
fn the_list_is_the_same_in_build_rs_the_capability_and_the_handler() {
    for name in EXPECTED {
        assert!(
            BUILD_RS.contains(&format!("\"{name}\"")),
            "{name} missing from build.rs"
        );
        let perm = format!("allow-{}", name.replace('_', "-"));
        assert!(
            CAPABILITY.contains(&format!("\"{perm}\"")),
            "{perm} missing from the capability"
        );
        assert!(
            LIB_RS.contains(&format!("commands::{name},")),
            "{name} not in the handler"
        );
    }
    let cap: serde_json::Value = serde_json::from_str(CAPABILITY).unwrap();
    let perms = cap["permissions"].as_array().unwrap();
    assert_eq!(
        perms.len(),
        EXPECTED.len(),
        "no other permission is granted"
    );
    assert!(
        perms
            .iter()
            .all(|p| p.as_str().unwrap().starts_with("allow-"))
    );
    assert_eq!(cap["windows"], serde_json::json!(["settings"]));
    assert!(cap.get("remote").is_none());
}
