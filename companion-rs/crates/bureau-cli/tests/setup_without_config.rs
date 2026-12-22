//! `claude-setup` and `omp-setup` need nothing of config.toml: the uninstaller runs them, and hooks
//! left behind would call a program that is gone on every prompt.
use std::process::Command;

#[test]
fn a_damaged_config_does_not_keep_the_hooks_in() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = tmp.path().join("claude");
    std::fs::create_dir(&claude).unwrap();
    let settings = claude.join("settings.json");
    std::fs::write(&settings, r#"{"model": "kept"}"#).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_bureau"))
            .args(args)
            .env("BUREAU_CONFIG_DIR", tmp.path())
            .env("CLAUDE_CONFIG_DIR", &claude)
            .env("HOME", tmp.path())
            .env("USERPROFILE", tmp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    let hooked = || {
        std::fs::read_to_string(&settings)
            .unwrap()
            .contains("claude-hook")
    };

    run(&["claude-setup", "--write"]);
    assert!(hooked());
    std::fs::write(tmp.path().join("config.toml"), "[board").unwrap();
    run(&["claude-setup", "--remove", "--write"]);
    assert!(!hooked());
    run(&["omp-setup", "--remove", "--write"]);
}
