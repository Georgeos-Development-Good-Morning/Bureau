//! The one way the companion asks the internet for something (net.py `http_get`): `WebGet`, a
//! blocking request with a size cap and one deadline for the whole exchange. The integrations
//! (Transit, STM, GitHub, LRCLIB, Govee, calendars, uptime) and the release checks (`releases`)
//! all take it, so their tests run against recorded replies.
//!
//! Blocking, because most callers are feeds that already run on a worker thread. Async code (the
//! release checks) goes through `get_async`, which hands the call to Tokio's blocking pool: no
//! runtime of its own, no blocking of an async thread. The real doors are in `bureau-runtime`
//! (`web_http`, `github_http`, `calendar_http`, `uptime_http`), each answering for its own hosts.

use std::sync::Arc;
use std::time::Duration;

/// Why a request gave nothing. The text never carries the request's address or any header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    /// The service answered, with this HTTP status (anything but 2xx; a redirect is one: the
    /// services are asked with the key in a header, which no redirect is allowed to carry).
    Status(u16),
    /// No answer worth having: unreachable, too slow, too big, cut short, refused here.
    Failed(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::Status(code) => write!(f, "HTTP {code}"),
            WebError::Failed(why) => f.write_str(why),
        }
    }
}

impl WebError {
    /// The service refused the key (or the account): asking again will not change that.
    pub fn is_rejection(&self) -> bool {
        matches!(self, WebError::Status(401 | 403))
    }
}

/// One GET: the reply's body, at most `max_bytes` of it, within `timeout` for the whole exchange.
/// Blocking; the feeds call it on a worker thread.
pub trait WebGet: Send + Sync {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError>;

    /// The general form: a body may be sent, and every HTTP status comes back as a reply (an
    /// `Err` is only for an exchange that gave no answer). The default is `get` for a GET, with
    /// no headers back, and refuses a POST; the real door and test fakes override it.
    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        if request.method != Method::Get || request.body.is_some() {
            return Err(WebError::Failed("this web door only does GET".into()));
        }
        match self.get(
            request.url,
            request.headers,
            request.max_bytes,
            request.timeout,
        ) {
            Ok(body) => Ok(WebReply {
                status: 200,
                headers: Vec::new(),
                body,
            }),
            Err(WebError::Status(status)) => Ok(WebReply {
                status,
                ..WebReply::default()
            }),
            Err(e) => Err(e),
        }
    }
}

/// How a request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A request that needs more than `WebGet::get`: a body to send, or the reply's status and headers
/// back (GitHub: GraphQL is a POST, `ETag` and the rate-limit headers are in the reply).
#[derive(Debug, Clone, Copy)]
pub struct WebRequest<'a> {
    pub method: Method,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub max_bytes: usize,
    pub timeout: Duration,
}

impl<'a> WebRequest<'a> {
    pub fn get(
        url: &'a str,
        headers: &'a [(&'a str, &'a str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Self {
        Self {
            method: Method::Get,
            url,
            headers,
            body: None,
            max_bytes,
            timeout,
        }
    }
}

/// The answer to a `WebRequest`: the status whatever it is (the caller decides what a 304, a 401
/// or a 429 means), the reply's headers (names in lower case), and the body, which is read
/// for a 2xx status only (but a 403 may carry the start of its text; any other is empty).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl WebReply {
    /// The body of a 2xx; any other status as the error `WebGet::get` gives for it.
    pub fn into_body(self) -> Result<Vec<u8>, WebError> {
        if (200..300).contains(&self.status) {
            Ok(self.body)
        } else {
            Err(WebError::Status(self.status))
        }
    }

    /// The first header called `name` (give it in lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A shared door, as the integrations and the release checks hold it.
pub type Web = Arc<dyn WebGet>;

/// `WebGet::get` from async code: the request runs on Tokio's blocking pool (a real door blocks
/// on its HTTP exchange), and this waits for it without holding an async thread.
pub async fn get_async(
    web: &Web,
    url: &str,
    headers: &[(&str, &str)],
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, WebError> {
    let web = web.clone();
    let url = url.to_owned();
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect();
    tokio::task::spawn_blocking(move || {
        let headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        web.get(&url, &headers, max_bytes, timeout)
    })
    .await
    .unwrap_or_else(|_| Err(WebError::Failed("the request was interrupted".into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Seen = Vec<(String, Vec<(String, String)>)>;

    struct Echo(Mutex<Seen>);

    impl WebGet for Echo {
        fn get(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _max: usize,
            _timeout: Duration,
        ) -> Result<Vec<u8>, WebError> {
            self.0.lock().unwrap().push((
                url.to_owned(),
                headers
                    .iter()
                    .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                    .collect(),
            ));
            if url.ends_with("/missing") {
                Err(WebError::Status(404))
            } else {
                Ok(b"ok".to_vec())
            }
        }
    }

    #[tokio::test]
    async fn get_async_hands_the_request_over_whole_and_brings_the_answer_back() {
        let echo = Arc::new(Echo(Mutex::default()));
        let web: Web = echo.clone();
        let got = get_async(
            &web,
            "https://x/a",
            &[("Accept", "json")],
            10,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(got, Ok(b"ok".to_vec()));
        let missing = get_async(&web, "https://x/missing", &[], 10, Duration::from_secs(1)).await;
        assert_eq!(missing, Err(WebError::Status(404)));
        let seen = echo.0.lock().unwrap();
        assert_eq!(seen[0].0, "https://x/a");
        assert_eq!(seen[0].1, [("Accept".to_string(), "json".to_string())]);
    }
}
