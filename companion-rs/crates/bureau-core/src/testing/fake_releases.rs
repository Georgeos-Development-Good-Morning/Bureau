//! A GitHub that has the releases a test published, behind the same door (`web::WebGet`) the
//! real one is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::tls::sha256_hex;
use crate::web::{Web, WebError, WebGet};

/// One request it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub max_bytes: usize,
}

/// With nothing published every address is a 404, as for a repository with no releases.
/// Clones share what they were asked, so a test keeps one and hands the door (`web`) to the code.
#[derive(Clone)]
pub struct FakeReleases {
    repo: String,
    listed: Vec<Value>,
    answers: HashMap<String, Result<Vec<u8>, WebError>>,
    asked: Arc<Mutex<Vec<Asked>>>,
}

/// The repository `o/r`.
impl Default for FakeReleases {
    fn default() -> Self {
        Self::of("o/r")
    }
}

impl FakeReleases {
    pub fn of(repo: &str) -> Self {
        Self {
            repo: repo.into(),
            listed: Vec::new(),
            answers: HashMap::new(),
            asked: Arc::default(),
        }
    }

    /// Where the releases are listed.
    pub fn list_url(&self) -> String {
        format!(
            "https://api.github.com/repos/{}/releases?per_page=30",
            self.repo
        )
    }

    /// Where a release's file is downloaded.
    pub fn file_url(&self, tag: &str, name: &str) -> String {
        format!(
            "https://github.com/{}/releases/download/{tag}/{name}",
            self.repo
        )
    }

    /// Lists the release `tag` with these files, each with its true size and digest, and serves
    /// them. Published again, a tag lists the new files only; the old ones are still served, as
    /// an address somebody kept would be.
    pub fn publish(self, tag: &str, files: &[(&str, &[u8])]) -> Self {
        let page = format!("https://github.com/{}/releases/tag/{tag}", self.repo);
        self.publish_with_page(tag, &page, files)
    }

    /// `publish`, with what GitHub says the release's page is.
    pub fn publish_with_page(mut self, tag: &str, page: &str, files: &[(&str, &[u8])]) -> Self {
        let mut assets = Vec::new();
        for (name, body) in files {
            let url = self.file_url(tag, name);
            assets.push(json!({
                "name": name,
                "size": body.len(),
                "browser_download_url": url,
                "digest": format!("sha256:{}", sha256_hex(body)),
            }));
            self.answers.insert(url, Ok(body.to_vec()));
        }
        self.listed.retain(|r| r["tag_name"] != tag);
        self.listed
            .push(json!({"tag_name": tag, "html_url": page, "assets": assets}));
        let list = serde_json::to_vec(&self.listed).unwrap();
        let url = self.list_url();
        self.saying(&url, Ok(list))
    }

    /// Answers `url` with exactly this: a listing GitHub should not send, a status, a file that
    /// is not the one listed.
    pub fn saying(mut self, url: &str, answer: Result<Vec<u8>, WebError>) -> Self {
        self.answers.insert(url.to_string(), answer);
        self
    }

    pub fn web(&self) -> Web {
        Arc::new(self.clone())
    }

    /// Every request so far, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

impl WebGet for FakeReleases {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        self.asked.lock().unwrap().push(Asked {
            url: url.to_string(),
            headers: headers
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            max_bytes,
        });
        self.answers
            .get(url)
            .cloned()
            .unwrap_or(Err(WebError::Status(404)))
    }
}
