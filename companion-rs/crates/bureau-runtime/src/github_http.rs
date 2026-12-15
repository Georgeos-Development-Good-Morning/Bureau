//! The door to GitHub's releases (releases.py `http_get`): `web::WebGet` over reqwest.
//!
//! Unlike the board, GitHub is on the internet, so the system's proxy is honoured. What is held
//! the same: https only, GitHub's hosts only (also after a redirect), TLS verified against the
//! system's roots, the reply capped, one deadline for the whole exchange (`http_exchange.rs`), and
//! the token sent to api.github.com only (and dropped on any redirect to another host).

use std::time::Duration;

use bureau_core::releases;
use bureau_core::web::{WebError, WebGet, WebRequest};
use reqwest::redirect::Policy;

use crate::http_exchange::HttpExchange;

const MAX_REDIRECTS: usize = 5;
const STRAYED: &str = "redirected to a host that isn't GitHub's";

pub struct GithubHttp {
    exchange: HttpExchange,
}

fn redirect_allowed(url: &reqwest::Url, hops: usize) -> bool {
    hops <= MAX_REDIRECTS && releases::allowed_redirect(url.as_str())
}

fn github_only_policy() -> Policy {
    Policy::custom(|attempt| {
        if redirect_allowed(attempt.url(), attempt.previous().len()) {
            attempt.follow()
        } else {
            attempt.error(STRAYED)
        }
    })
}

impl GithubHttp {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        let exchange = HttpExchange::new(github_only_policy())?.worded("GitHub", STRAYED);
        Ok(Self { exchange })
    }

    /// The door as the release checks take it (`web::Web`): `bureau check-update`,
    /// `bureau self-update` and the tray's update check.
    pub fn web() -> Result<bureau_core::web::Web, String> {
        Self::new().map(|g| std::sync::Arc::new(g) as bureau_core::web::Web)
    }
}

/// The token goes to the API and nowhere else.
fn visible_headers<'a>(url: &str, headers: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let to_api = releases::is_api_url(url);
    headers
        .iter()
        .filter(|(name, _)| to_api || !name.eq_ignore_ascii_case("authorization"))
        .cloned()
        .collect()
}

impl WebGet for GithubHttp {
    /// Blocking: called from a worker thread (the release checks go through `web::get_async`),
    /// never from async code.
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        if !releases::allowed_start(url) {
            return Err(WebError::Failed(
                "refusing to fetch that address: not GitHub".into(),
            ));
        }
        let kept = visible_headers(url, headers);
        self.exchange
            .ask(&WebRequest::get(url, &kept, max_bytes, timeout))?
            .into_body()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_exchange::testing::{ask, assert_error_texts, http, redirecting_to, serve};

    const LONG: Duration = Duration::from_secs(5);
    const TOKEN: &[(&str, &str)] = &[("Authorization", "Bearer SECRET-TOKEN")];

    #[tokio::test]
    async fn only_githubs_https_hosts_are_ever_asked() {
        let g = GithubHttp::new().unwrap();
        for url in [
            "http://api.github.com/x",
            "https://example.com/x",
            "https://github.com.evil.example/x",
            "http://127.0.0.1:1/x",
        ] {
            let e = g.get(url, &[], 10, Duration::from_secs(1)).unwrap_err();
            assert!(
                matches!(&e, WebError::Failed(m) if m.contains("not GitHub")),
                "{url}: {e:?}"
            );
        }
    }

    #[test]
    fn redirects_stay_on_githubs_hosts_and_are_few() {
        let ok = |u: &str, hops| redirect_allowed(&reqwest::Url::parse(u).unwrap(), hops);
        assert!(ok("https://objects.githubusercontent.com/x", 1));
        assert!(ok("https://github.com/x", 5));
        assert!(!ok("https://github.com/x", 6));
        assert!(!ok("https://evil.example/x", 0));
        assert!(!ok("http://github.com/x", 0));
        assert!(!ok("https://githubusercontent.com.evil.example/x", 0));
    }

    #[test]
    fn the_token_is_dropped_for_every_host_but_the_api() {
        let headers = [
            ("Authorization", "Bearer t"),
            ("authorization", "Bearer u"),
            ("Accept", "a"),
        ];
        let names = |url: &str| {
            visible_headers(url, &headers)
                .into_iter()
                .map(|(n, _)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("https://api.github.com/repos/o/r/releases"),
            ["Authorization", "authorization", "Accept"]
        );
        assert_eq!(
            names("https://github.com/o/r/releases/download/v1/x.bin"),
            ["Accept"]
        );
        assert_eq!(names("https://objects.githubusercontent.com/x"), ["Accept"]);
    }

    #[tokio::test]
    async fn the_error_texts_are_pinned() {
        let door = GithubHttp::new().unwrap();
        assert_error_texts(&door.exchange, "GitHub").await;
        let (port, _) = redirecting_to("http://127.0.0.1:1/x").await;
        let url = format!("http://127.0.0.1:{port}/x");
        assert_eq!(
            ask(&door.exchange, &url, &[], 100, LONG).await,
            Err(WebError::Failed(
                "redirected to a host that isn't GitHub's".into()
            ))
        );
        assert_eq!(
            door.get("https://example.com/", &[], 100, LONG),
            Err(WebError::Failed(
                "refusing to fetch that address: not GitHub".into()
            ))
        );
    }

    /// The real client refuses to follow a redirect to a host that isn't GitHub's, so the second
    /// server (another host as far as the client can tell: another port on loopback) is never
    /// asked at all, and the token goes nowhere.
    #[tokio::test]
    async fn a_redirect_off_github_is_refused_and_the_other_server_sees_nothing() {
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let (a_port, a_heads) = redirecting_to(&format!("http://127.0.0.1:{b_port}/x")).await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let door = GithubHttp::new().unwrap();
        let e = ask(&door.exchange, &url, TOKEN, 100, LONG)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("isn't GitHub")),
            "{e:?}"
        );
        assert_eq!(
            a_heads.lock().unwrap().len(),
            1,
            "the first server was asked"
        );
        assert!(
            b_heads.lock().unwrap().is_empty(),
            "the redirect target was never contacted"
        );
    }

    /// The host guard keeps loopback out of the real policy, so this is the level below it: the
    /// same exchange, with a policy that does follow loopback redirects. The token the caller
    /// attached reaches the first server and is not carried to the other one (reqwest drops
    /// `Authorization` when a redirect changes the host or port). `get` never attaches it to
    /// anything but api.github.com in the first place (`visible_headers`).
    #[tokio::test]
    async fn the_token_does_not_follow_a_redirect_to_another_server() {
        let exchange = HttpExchange::new(Policy::custom(|attempt| attempt.follow())).unwrap();
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let (a_port, a_heads) = redirecting_to(&format!("http://127.0.0.1:{b_port}/x")).await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let got = ask(&exchange, &url, TOKEN, 100, LONG).await;
        assert_eq!(got, Ok(b"elsewhere".to_vec()), "the redirect was followed");
        let (a, b) = (
            a_heads.lock().unwrap()[0].to_ascii_lowercase(),
            b_heads.lock().unwrap()[0].to_ascii_lowercase(),
        );
        assert!(a.contains("authorization: bearer secret-token"), "{a}");
        assert!(
            !b.contains("authorization") && !b.contains("secret-token"),
            "{b}"
        );
        assert!(!b.contains("referer"), "no Referer on the second hop: {b}");
    }
}
