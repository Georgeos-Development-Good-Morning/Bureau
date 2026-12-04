//! Its own test binary: it changes the process environment, which no other test may see.

use bureau_core::secrets::{SECRETS, env_secret, take_env_secrets};

#[test]
fn secrets_leave_the_environment_but_stay_readable() {
    // SAFETY: the only test in this binary, so no other thread reads the environment.
    unsafe {
        std::env::set_var("BUREAU_TOKEN", "tok-1");
        std::env::set_var("BUREAU_GOVEE_KEY", "gv-1");
        std::env::set_var("BUREAU_UNRELATED", "keep");
    }
    assert_eq!(
        env_secret("BUREAU_TOKEN").as_deref(),
        Some("tok-1"),
        "before: from the env"
    );
    take_env_secrets();
    for s in SECRETS {
        assert!(std::env::var_os(s.env).is_none(), "{} is still set", s.env);
    }
    assert_eq!(std::env::var("BUREAU_UNRELATED").as_deref(), Ok("keep"));
    assert_eq!(env_secret("BUREAU_TOKEN").as_deref(), Some("tok-1"));
    assert_eq!(env_secret("BUREAU_GOVEE_KEY").as_deref(), Some("gv-1"));
    assert_eq!(env_secret("BUREAU_STM_KEY"), None);
    take_env_secrets(); // again: nothing changes
    assert_eq!(env_secret("BUREAU_TOKEN").as_deref(), Some("tok-1"));
}
