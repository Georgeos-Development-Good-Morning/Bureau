//! The check for a newer installer (stage E2's `check_update_now`, and E4's first check 60 s
//! after launch). It only looks: nothing is downloaded or run.

use std::path::Path;
use std::sync::Arc;

use bureau_core::config;
use bureau_core::releases::Release;
use bureau_core::selfupdate::{self, UpdateError};
use bureau_core::status::UpdateView;
use bureau_core::text::printable;
use bureau_core::web::Web;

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
/// The files and the keychain are read on a blocking thread, and the HTTP client is made for
/// this check alone: it and its connections have no reason to outlive it.
pub async fn check_for_update(dir: &Path, current: &'static str) -> UpdateView {
    let dir = dir.to_path_buf();
    // The GitHub token: the repository is private, so its releases need it whether or not
    // config.toml has `[github]` (only the GitHub tab needs that section), the same rule as
    // `bureau check-update` and `bureau self-update` (docs/SECURITY.md).
    let read = tokio::task::spawn_blocking(move || {
        let cfg = config::load(&dir).map_err(|e| e.to_string())?;
        let skipped = selfupdate::load_state(&dir)
            .get("skipped")
            .and_then(|v| v.as_str().map(str::to_string));
        Ok::<_, String>((cfg, bureau_runtime::github_token(), skipped))
    })
    .await;
    let (cfg, token, skipped) = match read {
        Ok(Ok(read)) => read,
        Ok(Err(e)) => return update_view(Err(UpdateError::Refused(e)), current),
        Err(_) => {
            return UpdateView {
                state: "failed",
                version: None,
                message: "couldn't check for updates: the check was interrupted".into(),
            };
        }
    };
    let repo = bureau_core::updates::Settings::from_config(&cfg).repo;
    let get: Web = match bureau_runtime::github_http::GithubHttp::new() {
        Ok(g) => Arc::new(g),
        Err(e) => return update_view(Err(UpdateError::Refused(e)), current),
    };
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
