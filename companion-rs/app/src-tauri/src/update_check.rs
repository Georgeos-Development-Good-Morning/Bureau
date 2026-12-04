//! The check for a newer installer (stage E2's `check_update_now`, and E4's first check 60 s
//! after launch). It only looks: nothing is downloaded or run.

use std::path::Path;

use bureau_core::config;
use bureau_core::releases::Release;
use bureau_core::selfupdate::{self, UpdateError};
use bureau_core::status::UpdateView;
use bureau_core::text::printable;
use tokio::runtime::Builder;

/// The words for what `selfupdate::check` found. Nothing from GitHub is shown unclipped.
pub fn update_view(found: Result<Option<Release>, UpdateError>, current: &str) -> UpdateView {
    match found {
        Ok(Some(offer)) => UpdateView {
            state: "available",
            message: format!(
                "Bureau {} is available (you have {})",
                printable(&offer.version, 40),
                printable(current, 40)
            ),
            version: Some(printable(&offer.version, 40)),
        },
        Ok(None) => UpdateView {
            state: "current",
            version: None,
            message: format!(
                "Bureau {} is up to date (or no release is published yet)",
                printable(current, 40)
            ),
        },
        Err(e) => UpdateView {
            state: "failed",
            version: None,
            message: format!(
                "couldn't check for updates: {}",
                printable(&e.to_string(), 160)
            ),
        },
    }
}

/// Asks GitHub whether a newer installer exists. Only looks: nothing is downloaded or run.
///
/// Runs on a thread and a small runtime of its own, both gone when it is done: the release
/// lookup's `Get` is not `Sync`, so its future can't be spawned on the shared runtime, and the
/// HTTP client and its connections have no reason to outlive the check.
pub async fn check_for_update(dir: &Path, current: &'static str) -> UpdateView {
    let dir = dir.to_path_buf();
    let failed = |why: String| UpdateView {
        state: "failed",
        version: None,
        message: format!("couldn't check for updates: {}", printable(&why, 160)),
    };
    let joined = tokio::task::spawn_blocking(move || {
        match Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(look(&dir, current)),
            Err(e) => failed(e.to_string()),
        }
    })
    .await;
    joined.unwrap_or_else(|_| UpdateView {
        state: "failed",
        version: None,
        message: "couldn't check for updates: the check was interrupted".into(),
    })
}

async fn look(dir: &Path, current: &str) -> UpdateView {
    let cfg = match config::load(dir) {
        Ok(c) => c,
        Err(e) => return update_view(Err(UpdateError::Refused(e.to_string())), current),
    };
    let repo = bureau_core::updates::Settings::from_config(&cfg).repo;
    let get = match bureau_cli::github_http::GithubHttp::new() {
        Ok(g) => g,
        Err(e) => return update_view(Err(UpdateError::Refused(e)), current),
    };
    // The GitHub token (a private repository needs one) is read from the keychain only when
    // config.toml has a `[github]` section, as for the firmware check (docs/REVIEW_2026-12-02.md):
    // a config without one never causes a keychain read. The read is off the async threads.
    let token = if cfg.rest.contains_key("github") {
        tokio::task::spawn_blocking(bureau_cli::github_token)
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };
    let skipped = selfupdate::load_state(dir)
        .get("skipped")
        .and_then(|v| v.as_str().map(str::to_string));
    update_view(
        selfupdate::check(&get, &repo, &token, current, skipped.as_deref()).await,
        current,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_check_found_is_put_in_words() {
        let offer = Release {
            tag: "v9.9.9".into(),
            version: "9.9.9\u{1b}[31m".into(),
            name: String::new(),
            url: String::new(),
            size: 0,
            sha256: None,
            api_url: String::new(),
            page: String::new(),
        };
        let v = update_view(Ok(Some(offer)), "0.3.0");
        assert_eq!(
            (v.state, v.version.as_deref()),
            ("available", Some("9.9.9[31m"))
        );
        assert_eq!(update_view(Ok(None), "0.3.0").state, "current");
        let v = update_view(Err(UpdateError::Refused("no".into())), "0.3.0");
        assert_eq!(v.state, "failed");
        assert!(v.message.contains("no"));
    }
}
