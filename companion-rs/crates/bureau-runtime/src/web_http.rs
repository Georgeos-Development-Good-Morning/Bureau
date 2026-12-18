//! The door to the Transit app, STM, the GitHub API, LRCLIB, Govee's developer API and
//! Cloudflare's speed test:
//! `bureau_providers::web::WebGet` over reqwest.
//!
//! One door is made for one service (`Service`): it answers for that service's host alone, and
//! sends only the header that service takes (`apiKey` to Transit and STM, `Authorization` to
//! GitHub, `Govee-API-Key` to Govee, none to LRCLIB or Cloudflare), so a key made for one service can't be sent to another by
//! a mistake in the caller.
//!
//! These are on the internet, so the system's proxy is honoured (only the board is reached
//! around it). What is held: https only, the
//! service's own host only, TLS verified against the system's roots, **no redirect is ever
//! followed** (the key travels in a header, and a redirect could carry it to another host), the
//! reply capped, one deadline for the whole exchange, and an error text that never carries the
//! address or a header (`http_exchange.rs`).

use std::time::Duration;

use bureau_providers::web::{Service, WebError, WebGet, WebReply, WebRequest};
use reqwest::redirect::Policy;

use crate::http_exchange::HttpExchange;

pub struct HttpWeb {
    exchange: HttpExchange,
    service: Service,
}

impl HttpWeb {
    /// A door for `service`. Fails (with a text that carries no address) if the HTTP client
    /// can't be built.
    pub fn new(service: Service) -> Result<Self, String> {
        Ok(Self {
            exchange: HttpExchange::new(Policy::none())?,
            service,
        })
    }

    /// The hosts `service` answers on: those of its own addresses (named at each `Service`).
    fn hosts(service: Service) -> &'static [&'static str] {
        match service {
            Service::Transit => &["external.transitapp.com"],
            Service::Stm => &["api.stm.info"],
            Service::Github => &["api.github.com"],
            Service::Lrclib => &["lrclib.net"],
            Service::Govee => &["openapi.api.govee.com"],
            Service::Speedtest => &["speed.cloudflare.com"],
        }
    }

    /// The header that carries `service`'s credential, and no other (None: it takes none).
    fn credential_header(service: Service) -> Option<&'static str> {
        match service {
            Service::Transit | Service::Stm => Some("apikey"),
            Service::Github => Some("authorization"),
            Service::Lrclib | Service::Speedtest => None,
            Service::Govee => Some("govee-api-key"),
        }
    }

    /// Whether `url` is one of `service`'s own: https, its host, its port, no login in it.
    fn permitted(service: Service, url: &str) -> bool {
        let Ok(url) = reqwest::Url::parse(url) else {
            return false;
        };
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| Self::hosts(service).contains(&h))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    }

    /// Whether `request` may be sent at all: to this service's host, and with no credential
    /// header but the one this service takes (the Transit and STM key is never sent to GitHub,
    /// nor the GitHub token to either of them).
    pub(crate) fn allowed(service: Service, request: &WebRequest<'_>) -> bool {
        let own = Self::credential_header(service);
        Self::permitted(service, request.url)
            && request.headers.iter().all(|(name, _)| {
                let name = name.to_ascii_lowercase();
                !matches!(name.as_str(), "apikey" | "authorization" | "govee-api-key")
                    || Some(name.as_str()) == own
            })
    }
}

impl WebGet for HttpWeb {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        self.call(&WebRequest::get(url, headers, max_bytes, timeout))?
            .into_body()
    }

    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        if !Self::allowed(self.service, request) {
            return Err(WebError::Failed(
                "refusing to fetch that address: not this service's".into(),
            ));
        }
        self.exchange.ask(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_exchange::testing::{ask, assert_error_texts, http, redirecting_to, serve};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    const LONG: Duration = Duration::from_secs(5);

    fn web() -> HttpWeb {
        HttpWeb::new(Service::Transit).unwrap()
    }

    #[tokio::test]
    async fn the_error_texts_are_pinned() {
        assert_error_texts(&web().exchange, "127.0.0.1").await;
        assert_eq!(
            web().get("https://example.com/", &[], 100, LONG),
            Err(WebError::Failed(
                "refusing to fetch that address: not this service's".into()
            ))
        );
    }

    /// A redirect is a refusal, whatever it points at: the key header is never carried anywhere,
    /// and the other server is never contacted.
    #[tokio::test]
    async fn a_redirect_is_never_followed_and_carries_no_key() {
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let (a_port, a_heads) = redirecting_to(&format!("http://127.0.0.1:{b_port}/x")).await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let got = ask(
            &web().exchange,
            &url,
            &[("apiKey", "SECRET-KEY")],
            100,
            LONG,
        )
        .await;
        assert_eq!(got, Err(WebError::Status(302)));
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

    #[tokio::test]
    async fn an_error_text_has_neither_the_address_nor_the_key() {
        // Nothing listens here: the connection is refused.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let url = format!("http://127.0.0.1:{port}/path?apiKey=SECRET-IN-URL");
        let e = ask(
            &web().exchange,
            &url,
            &[("apiKey", "SECRET-KEY")],
            100,
            LONG,
        )
        .await
        .unwrap_err();
        let text = e.to_string();
        assert!(
            !text.contains("SECRET") && !text.contains("/path"),
            "{text}"
        );
    }

    const SERVICES: [(Service, &[&str]); 6] = [
        (
            Service::Transit,
            &[
                "https://external.transitapp.com/v4/public/stop_departures?global_stop_ids=STM%3A1",
                "https://external.transitapp.com/v3/public/nearby_stops",
            ],
        ),
        (
            Service::Stm,
            &[
                "https://api.stm.info/pub/od/gtfs-rt/ic/v2/tripUpdates",
                "https://api.stm.info/pub/od/i3/v2/messages/etatservice",
            ],
        ),
        (
            Service::Github,
            &[
                "https://api.github.com/graphql",
                "https://api.github.com/search/issues?per_page=1&q=is%3Aopen",
            ],
        ),
        (
            Service::Lrclib,
            &[
                "https://lrclib.net/api/get?artist_name=Band&track_name=Song",
                "https://lrclib.net/api/search?artist_name=Band&track_name=Song",
            ],
        ),
        (
            Service::Govee,
            &[
                "https://openapi.api.govee.com/router/api/v1/device/scenes",
                "https://openapi.api.govee.com/router/api/v1/device/control",
            ],
        ),
        (
            Service::Speedtest,
            &[
                "https://speed.cloudflare.com/__down?bytes=2000000",
                "https://speed.cloudflare.com/__up",
            ],
        ),
    ];

    #[test]
    fn a_door_asks_its_own_services_https_addresses_and_no_other_service() {
        for (service, own) in SERVICES {
            for ok in own {
                assert!(HttpWeb::permitted(service, ok), "{service:?} {ok}");
            }
            // Another service's address is as foreign as any other.
            for (other, theirs) in SERVICES {
                if other != service {
                    for url in theirs {
                        assert!(!HttpWeb::permitted(service, url), "{service:?} {url}");
                    }
                }
            }
            let host = HttpWeb::hosts(service)[0];
            for bad in [
                format!("http://{host}/x"),
                format!("https://{host}.evil.example/x"),
                format!("https://evil.example/{host}"),
                format!("https://user:pw@{host}/x"),
                format!("https://{host}:8443/x"),
                format!("https://{host}@evil.example/x"),
                format!("ftp://{host}/x"),
                "https://example.com/x".into(),
                "http://127.0.0.1:1/x".into(),
                "not a url".into(),
                String::new(),
            ] {
                assert!(!HttpWeb::permitted(service, &bad), "{service:?} {bad}");
            }
        }
    }

    #[tokio::test]
    async fn get_refuses_any_other_address_before_connecting() {
        let (port, heads) = serve(http("200 OK", "x")).await;
        let w = Arc::new(web());
        let url = format!("http://127.0.0.1:{port}/x");
        let e = tokio::task::spawn_blocking(move || w.get(&url, &[], 10, Duration::from_secs(1)))
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("not this service")),
            "{e:?}"
        );
        assert!(heads.lock().unwrap().is_empty(), "nothing was sent");
    }

    #[test]
    fn a_credential_goes_to_its_own_service_and_to_nothing_else() {
        let ask = |service, url, headers: &[(&str, &str)]| {
            HttpWeb::allowed(service, &WebRequest::get(url, headers, 100, LONG))
        };
        let github = "https://api.github.com/graphql";
        let stm = "https://api.stm.info/pub/od/i3/v2/messages/etatservice";
        let transit = "https://external.transitapp.com/v4/public/x";
        let token = [("Authorization", "Bearer secret")];
        let key = [("apiKey", "k")];

        // The GitHub token: GitHub's door, GitHub's host.
        assert!(ask(Service::Github, github, &token));
        assert!(ask(Service::Github, github, &[("authorization", "x")]));
        assert!(!ask(Service::Stm, stm, &token));
        assert!(!ask(Service::Transit, transit, &token));
        assert!(!ask(
            Service::Github,
            "https://api.github.com.evil.example/graphql",
            &token
        ));
        assert!(!ask(
            Service::Github,
            "http://api.github.com/graphql",
            &token
        ));

        // The Transit and STM key: those doors and hosts, never GitHub's.
        assert!(ask(Service::Stm, stm, &key));
        assert!(ask(Service::Transit, transit, &key));
        assert!(ask(Service::Transit, transit, &[("APIKEY", "k")]));
        assert!(!ask(Service::Github, github, &key));
        assert!(!ask(Service::Github, github, &[("APIKEY", "k")]));
        // ...and not to the other one's host, whichever header names it.
        assert!(!ask(Service::Stm, transit, &key));
        assert!(!ask(Service::Transit, stm, &key));

        // LRCLIB takes no credential: its door sends none, and only to its own host.
        let lrclib = "https://lrclib.net/api/get?artist_name=Band";
        assert!(ask(Service::Lrclib, lrclib, &[("User-Agent", "u")]));
        assert!(!ask(Service::Lrclib, lrclib, &token));
        assert!(!ask(Service::Lrclib, lrclib, &key));
        assert!(!ask(Service::Lrclib, github, &[]));
        assert!(!ask(Service::Github, lrclib, &token));
        assert!(!ask(
            Service::Lrclib,
            "https://lrclib.net:8443/api/get",
            &[]
        ));

        // Govee's key: its own door and host, never any other's, and no other key to it.
        let govee = "https://openapi.api.govee.com/router/api/v1/device/scenes";
        let govee_key = [("Govee-API-Key", "g")];
        assert!(ask(Service::Govee, govee, &govee_key));
        assert!(ask(Service::Govee, govee, &[("govee-api-key", "g")]));
        assert!(ask(
            Service::Govee,
            govee,
            &[("Content-Type", "application/json")]
        ));
        assert!(!ask(Service::Govee, govee, &token));
        assert!(!ask(Service::Govee, govee, &key));
        assert!(!ask(Service::Github, github, &govee_key));
        assert!(!ask(Service::Transit, transit, &govee_key));
        assert!(!ask(Service::Stm, stm, &[("GOVEE-API-KEY", "g")]));
        assert!(!ask(Service::Lrclib, lrclib, &govee_key));
        assert!(!ask(Service::Govee, github, &govee_key));
        assert!(!ask(Service::Govee, lrclib, &[]));
        assert!(!ask(
            Service::Govee,
            "https://openapi.api.govee.com.evil.example/x",
            &govee_key
        ));

        // The speed test takes no credential, whosever it is.
        let speed = "https://speed.cloudflare.com/__up";
        assert!(ask(Service::Speedtest, speed, &[]));
        for foreign in [&token, &key, &govee_key] {
            assert!(!ask(Service::Speedtest, speed, foreign));
        }

        // Headers that carry no credential are free.
        let plain = [("Accept", "a")];
        assert!(ask(Service::Github, github, &plain));
        assert!(ask(Service::Stm, stm, &[]));
    }
}
