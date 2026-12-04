//! GitHub Releases, one way (releases.py): what the firmware check and the companion's own
//! update both do before they diverge. No network here: `Get` is the one door, and
//! `bureau-cli`'s `github_http.rs` is what stands behind it.
//!
//! The rules, in one place:
//!
//! - Which release. Firmware and companion releases share one repository, so each reader looks
//!   at the newest `PER_PAGE` releases and takes the highest version among those that are
//!   published (not a draft, not a pre-release) and carry its file.
//! - Hosts. The first request goes to github.com or api.github.com over https. A redirect may
//!   also go to `*.githubusercontent.com`, still https only (that guard is `Get`'s to keep:
//!   `allowed_redirect`).
//! - The token (a parameter; nothing here looks one up) is sent to api.github.com only. With
//!   one, a file is read through the API (`Accept: application/octet-stream`), which is what
//!   works in a private repository; without, the public download link.
//! - Size: a download is capped at the published size (+4 KB) and must come to exactly it.
//! - SHA-256: from the asset's `digest`, else `<asset>.sha256` next to it, else the release
//!   notes. When one is known the file must match.
//! - Versions: `v1.2.3`, `1.2`, `1.2.3-rc1`, `1.2.3+build` read; a `-suffix` sorts below the same
//!   number without it; anything else is unreadable, and an unreadable version is never newer.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::Value;

use crate::text::printable;

pub const API: &str = "https://api.github.com";
pub const API_HOST: &str = "api.github.com";
const START_HOSTS: [&str; 2] = ["github.com", API_HOST];
const FILE_HOST_SUFFIX: &str = ".githubusercontent.com";
pub const MAX_API_BYTES: usize = 1 << 20;
pub const MAX_LIST_BYTES: usize = 4 << 20;
pub const PER_PAGE: usize = 30;
pub const MAX_SMALL_BYTES: usize = 4096;
const SLACK_BYTES: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    /// The repository has no release yet, or none with the wanted file.
    #[error("{0}")]
    NoRelease(String),
    /// GitHub's answer, or a file from it, can't be used (the text says why).
    #[error("{0}")]
    Bad(String),
}

fn bad<T>(text: impl Into<String>) -> Result<T, ReleaseError> {
    Err(ReleaseError::Bad(text.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The tag without its `v`.
    pub version: String,
    /// The wanted file.
    pub name: String,
    /// Its public download address.
    pub url: String,
    /// 0 when GitHub gave none.
    pub size: u64,
    /// Lower-case hex; None when the release gives none.
    pub sha256: Option<String>,
    /// The file through the API: what a token can read in a private repository.
    pub api_url: String,
    /// The release's web page.
    pub page: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GetError {
    #[error("GitHub answered {0}")]
    Status(u16),
    #[error("{0}")]
    Failed(String),
}

pub type Fetched<'a> = Pin<Box<dyn Future<Output = Result<Vec<u8>, GetError>> + Send + 'a>>;

/// A GET to GitHub: https only, GitHub's hosts only, size capped, TLS verified, bounded by one
/// deadline across redirects and body reads, the token dropped on any host but api.github.com.
pub trait Get: Send + Sync {
    fn get<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(&'a str, String)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Fetched<'a>;
}

// ---- versions -----------------------------------------------------------------------------

/// A parsed version: (major, minor, patch, release?).
pub type Version = (u32, u32, u32, u8);

/// (major, minor, patch, 1) for a release, (..., 0) for a pre-release (`-rc1`), None when it
/// isn't numbers and dots. `1.2` is 1.2.0. Tuples compare as versions do.
pub fn parse_version(text: &str) -> Option<Version> {
    let t = text.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let number = |s: &str| -> Option<(u32, usize)> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (1..=6)
            .contains(&n)
            .then(|| (s[..n].parse().unwrap_or(0), n))
    };
    let (major, n) = number(t)?;
    let rest = t[n..].strip_prefix('.')?;
    let (minor, n) = number(rest)?;
    let mut rest = &rest[n..];
    let mut patch = 0;
    if let Some(after) = rest.strip_prefix('.') {
        let (p, n) = number(after)?;
        patch = p;
        rest = &after[n..];
    }
    let mut pre = false;
    if let Some(after) = rest.strip_prefix('-') {
        let n = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-')
            .count();
        if n == 0 {
            return None;
        }
        pre = true;
        rest = &after[n..];
    }
    if let Some(after) = rest.strip_prefix('+') {
        if !after
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b))
        {
            return None;
        }
        rest = "";
    }
    rest.is_empty()
        .then_some((major, minor, patch, u8::from(!pre)))
}

/// Strictly newer. An unreadable version is never newer (nothing is offered on a guess).
pub fn is_newer(candidate: Option<&str>, current: Option<&str>) -> bool {
    match (
        candidate.and_then(parse_version),
        current.and_then(parse_version),
    ) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

// ---- hosts --------------------------------------------------------------------------------

/// (scheme, host) of an absolute URL; empty strings when it isn't one. A user name, a backslash
/// or a port other than 443 makes it unusable here (stricter than the Python companion).
fn scheme_host(url: &str) -> (String, String) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Default::default();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains(['@', '\\']) || url.contains(['\\', ' ']) {
        return Default::default();
    }
    let host = match authority.rsplit_once(':') {
        Some((h, "443")) => h,
        Some(_) => return Default::default(),
        None => authority,
    };
    (scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
}

pub fn allowed_start(url: &str) -> bool {
    let (scheme, host) = scheme_host(url);
    scheme == "https" && START_HOSTS.contains(&host.as_str())
}

pub fn allowed_redirect(url: &str) -> bool {
    let (scheme, host) = scheme_host(url);
    scheme == "https" && (START_HOSTS.contains(&host.as_str()) || host.ends_with(FILE_HOST_SUFFIX))
}

pub fn is_api_url(url: &str) -> bool {
    scheme_host(url) == ("https".to_string(), API_HOST.to_string())
}

// ---- checksums ----------------------------------------------------------------------------

fn is_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b.to_ascii_lowercase())
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(is_hex)
}

/// Every run of exactly 64 hex digits in `line`.
fn hashes_in(line: &str) -> Vec<String> {
    let b = line.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if is_hex(b[i]) {
            let end = i + b[i..].iter().take_while(|c| is_hex(**c)).count();
            if end - i == 64 {
                out.push(line[i..end].to_ascii_lowercase());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-'
}

/// `name` on its own in `line`: not part of a longer name either side.
fn names_file(line: &str, name: &str) -> bool {
    let (l, n) = (line.to_ascii_lowercase(), name.to_ascii_lowercase());
    let mut from = 0;
    while let Some(at) = l[from..].find(&n) {
        let (start, end) = (from + at, from + at + n.len());
        let before = start == 0 || !word_char(l.as_bytes()[start - 1]);
        let after = end == l.len() || !word_char(l.as_bytes()[end]);
        if before && after {
            return true;
        }
        from = start + 1;
    }
    false
}

/// `sha256:`, `sha-256 =` ... then spaces: the label some checksum lines carry.
fn strip_label(line: &str) -> &str {
    let l = line.to_ascii_lowercase();
    let Some(rest) = l.strip_prefix("sha") else {
        return line;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let Some(rest) = rest.strip_prefix("256") else {
        return line;
    };
    let rest = rest.trim_start();
    match rest.strip_prefix([':', '=']) {
        Some(after) => line[line.len() - after.len()..].trim_start(),
        None => line,
    }
}

/// A SHA-256 out of a checksum file or release notes. A line counts when it has a 64-digit hex
/// and names the file (`<hex>  bureau.bin`, `bureau.bin: <hex>`). With `sole` (the text can only
/// be about this file) a line that is just the hex, or `sha256: <hex>`, counts too.
pub fn sha_from(text: &str, name: &str, sole: bool) -> Result<Option<String>, ReleaseError> {
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        if names_file(line, name) {
            found.extend(hashes_in(line));
        } else if sole {
            let t = strip_label(line.trim());
            if hex64(t) {
                found.push(t.to_ascii_lowercase());
            }
        }
    }
    found.sort();
    found.dedup();
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => bad("conflicting release checksums"),
    }
}

/// One line of a `.sha256` file: GNU (`<hex>  *name`), BSD (`SHA256 (name) = <hex>`),
/// `name: <hex>`, or the bare hex (with its label).
fn sidecar_line(line: &str, name: &str) -> Option<String> {
    let t = line.trim();
    let lower = t.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    // GNU: <hex> whitespace [*]name
    // `get` rather than slicing: byte 64 may be inside a multi-byte character of a hostile line.
    if let (Some(head), Some(tail)) = (t.get(..64), t.get(64..))
        && !tail.is_empty()
        && hex64(head)
    {
        let rest = tail.trim_start();
        if rest.len() < tail.len()
            && rest
                .strip_prefix('*')
                .unwrap_or(rest)
                .eq_ignore_ascii_case(name)
        {
            return Some(head.to_ascii_lowercase());
        }
    }
    // BSD: sha-?256 \s* ( name ) \s* = \s* <hex>
    if let Some(rest) = lower.strip_prefix("sha") {
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        if let Some(rest) = rest.strip_prefix("256") {
            let rest = rest.trim_start();
            if let Some(rest) = rest
                .strip_prefix('(')
                .and_then(|r| r.strip_prefix(n.as_str()))
                .and_then(|r| r.strip_prefix(')'))
                && let Some(h) = rest.trim_start().strip_prefix('=')
                && hex64(h.trim_start())
            {
                return Some(h.trim_start().into());
            }
        }
    }
    // name : <hex>
    if let Some(rest) = lower.strip_prefix(n.as_str())
        && let Some(h) = rest.trim_start().strip_prefix(':')
        && hex64(h.trim_start())
    {
        return Some(h.trim_start().into());
    }
    // bare, with or without a label
    let bare = strip_label(t);
    hex64(bare).then(|| bare.to_ascii_lowercase())
}

fn sidecar_sha(text: &str, name: &str) -> Result<String, ReleaseError> {
    let mut found: Vec<String> = text.lines().filter_map(|l| sidecar_line(l, name)).collect();
    found.sort();
    found.dedup();
    match found.len() {
        0 => bad("release checksum file has no valid SHA-256 for this asset"),
        1 => Ok(found.remove(0)),
        _ => bad("conflicting release checksums"),
    }
}

// ---- reading a release --------------------------------------------------------------------

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn api_asset(asset: &Value) -> String {
    let u = text_of(asset, "url");
    if is_api_url(u) {
        u.to_string()
    } else {
        String::new()
    }
}

/// Python's truthiness, which is what `obj.get("draft") or obj.get("prerelease")` used.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_published(obj: &Value) -> bool {
    !["draft", "prerelease"]
        .iter()
        .any(|k| obj.get(*k).is_some_and(truthy))
}

fn assets_of(obj: &Value) -> Vec<&Value> {
    obj.get("assets")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|x| x.is_object()).collect())
        .unwrap_or_default()
}

/// The release and any checksum assets still to be fetched (public url, api url).
pub fn parse_release(
    obj: &Value,
    pick_asset: &dyn Fn(&str) -> bool,
    want: &str,
) -> Result<(Release, Vec<(String, String)>), ReleaseError> {
    if !obj.is_object() {
        return bad("GitHub's answer wasn't a release");
    }
    let tag = text_of(obj, "tag_name");
    if parse_version(tag).is_none() {
        return bad(format!(
            "release tag {:?} isn't a version (v1.2.3)",
            printable(tag, 40)
        ));
    }
    if !is_published(obj) {
        return Err(ReleaseError::NoRelease(format!(
            "release {} is a draft or pre-release",
            printable(tag, 40)
        )));
    }
    let assets = assets_of(obj);
    let Some(asset) = assets.iter().find(|a| pick_asset(text_of(a, "name"))) else {
        return Err(ReleaseError::NoRelease(format!(
            "release {} has no {want} attached",
            printable(tag, 40)
        )));
    };
    let name = text_of(asset, "name").to_string();
    let url = text_of(asset, "browser_download_url");
    if !allowed_start(url) {
        return bad(format!(
            "release {}'s {} isn't on GitHub",
            printable(tag, 40),
            printable(&name, 60)
        ));
    }
    let size = asset.get("size").and_then(Value::as_u64).unwrap_or(0);
    let mut sha = None;
    match asset.get("digest") {
        None | Some(Value::Null) => {}
        Some(Value::String(d)) if d.is_empty() => {}
        Some(Value::String(d))
            if d.to_ascii_lowercase().starts_with("sha256:") && hex64(&d[7..]) =>
        {
            sha = Some(d[7..].to_ascii_lowercase());
        }
        Some(_) => return bad("invalid release asset digest"),
    }
    let mut sidecars = Vec::new();
    if sha.is_none() {
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let wanted = [
            format!("{name}.sha256").to_lowercase(),
            format!("{stem}.sha256").to_lowercase(),
        ];
        for a in &assets {
            if wanted.contains(&text_of(a, "name").to_lowercase()) {
                let u = text_of(a, "browser_download_url");
                if !allowed_start(u) {
                    return bad("release checksum file isn't on GitHub");
                }
                sidecars.push((u.to_string(), api_asset(a)));
            }
        }
    }
    if sha.is_none()
        && sidecars.is_empty()
        && let Some(body) = obj.get("body").and_then(Value::as_str)
    {
        let others = assets
            .iter()
            .filter(|a| {
                text_of(a, "name") != name
                    && !text_of(a, "name").to_lowercase().ends_with(".sha256")
            })
            .count();
        sha = sha_from(body, &name, others == 0)?;
    }
    let release = Release {
        tag: tag.to_string(),
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        name,
        url: url.to_string(),
        size,
        sha256: sha,
        api_url: api_asset(asset),
        page: text_of(obj, "html_url").to_string(),
    };
    Ok((release, sidecars))
}

/// The newest published release in `listing` with a file `pick_asset` says yes to: highest
/// version first, the list's own order (newest first) between equal ones.
fn pick<'a>(
    listing: &'a Value,
    pick_asset: &dyn Fn(&str) -> bool,
    want: &str,
) -> Result<&'a Value, ReleaseError> {
    let Some(list) = listing.as_array() else {
        return bad("GitHub's answer wasn't a list of releases");
    };
    if list.is_empty() {
        return Err(ReleaseError::NoRelease("no releases yet".into()));
    }
    let mut best: Option<(Version, &Value)> = None;
    let mut unreadable: Option<&str> = None;
    for obj in list {
        if !obj.is_object() || !is_published(obj) {
            continue;
        }
        if !assets_of(obj)
            .iter()
            .any(|a| pick_asset(text_of(a, "name")))
        {
            continue;
        }
        match parse_version(text_of(obj, "tag_name")) {
            None => {
                unreadable.get_or_insert(text_of(obj, "tag_name"));
            }
            Some(key) if best.is_none_or(|(k, _)| key > k) => best = Some((key, obj)),
            Some(_) => {}
        }
    }
    if let Some((_, obj)) = best {
        return Ok(obj);
    }
    if let Some(tag) = unreadable {
        return bad(format!(
            "release tag {:?} isn't a version (v1.2.3)",
            printable(tag, 40)
        ));
    }
    Err(ReleaseError::NoRelease(format!(
        "no published release has {want} attached"
    )))
}

fn repo_ok(repo: &str) -> bool {
    let part = |s: &str| {
        s != "."
            && s != ".."
            && (1..=100).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    repo.split_once('/')
        .is_some_and(|(a, b)| part(a) && part(b))
}

async fn file_get(
    get: &dyn Get,
    public: &str,
    api: &str,
    token: &str,
    max: usize,
    timeout: Duration,
) -> Result<Vec<u8>, GetError> {
    if !token.is_empty() && !api.is_empty() {
        let headers = [
            ("Accept", "application/octet-stream".to_string()),
            ("Authorization", format!("Bearer {token}")),
        ];
        return get.get(api, &headers, max, timeout).await;
    }
    get.get(public, &[], max, timeout).await
}

const GET_TIMEOUT: Duration = Duration::from_secs(30);

/// The newest published release with the one file `pick_asset(name)` says yes to, out of the
/// repository's newest `PER_PAGE` releases.
pub async fn latest(
    get: &dyn Get,
    repo: &str,
    token: &str,
    pick_asset: &dyn Fn(&str) -> bool,
    want: &str,
) -> Result<Release, ReleaseError> {
    if !repo_ok(repo) {
        return bad(format!(
            "[updates] repo must be owner/name, not {:?}",
            printable(repo, 60)
        ));
    }
    let mut headers = vec![
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-GitHub-Api-Version", "2022-11-28".to_string()),
    ];
    if !token.is_empty() {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    let url = format!("{API}/repos/{repo}/releases?per_page={PER_PAGE}");
    let body = match get.get(&url, &headers, MAX_LIST_BYTES, GET_TIMEOUT).await {
        Ok(b) => b,
        Err(GetError::Status(404)) => {
            return Err(ReleaseError::NoRelease("no releases yet".into()));
        }
        Err(e) => return bad(e.to_string()),
    };
    let Ok(listing) = serde_json::from_slice::<Value>(&body) else {
        return bad("GitHub's answer wasn't JSON");
    };
    let (mut release, sidecars) =
        parse_release(pick(&listing, pick_asset, want)?, pick_asset, want)?;
    for (public, api) in sidecars {
        let body = file_get(get, &public, &api, token, MAX_SMALL_BYTES, GET_TIMEOUT)
            .await
            .map_err(|_| ReleaseError::Bad("couldn't read the release checksum file".into()))?;
        if body.len() > MAX_SMALL_BYTES {
            return bad("release checksum file is too large");
        }
        let text = String::from_utf8(body)
            .map_err(|_| ReleaseError::Bad("couldn't read the release checksum file".into()))?;
        let sha = sidecar_sha(text.trim_start_matches('\u{feff}'), &release.name)?;
        if release.sha256.as_ref().is_some_and(|s| *s != sha) {
            return bad("conflicting release checksums");
        }
        release.sha256 = Some(sha);
    }
    Ok(release)
}

/// The release's file, checked: size cap (`max_bytes`, or the published size when smaller), the
/// published size exactly, and its SHA-256 when one is known.
pub async fn download(
    get: &dyn Get,
    rel: &Release,
    token: &str,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, ReleaseError> {
    let cap = if rel.size > 0 {
        max_bytes.min(usize::try_from(rel.size.saturating_add(SLACK_BYTES)).unwrap_or(usize::MAX))
    } else {
        max_bytes
    };
    let data = file_get(get, &rel.url, &rel.api_url, token, cap, timeout)
        .await
        .map_err(|e| ReleaseError::Bad(e.to_string()))?;
    if data.len() > cap {
        return bad(format!(
            "{} exceeds the download limit",
            printable(&rel.name, 80)
        ));
    }
    if rel.size > 0 && data.len() as u64 != rel.size {
        return bad(format!(
            "{} came to {} bytes, GitHub says {}",
            printable(&rel.name, 80),
            data.len(),
            rel.size
        ));
    }
    if let Some(want) = &rel.sha256
        && crate::ota::sha256_hex(&data) != *want
    {
        return bad(format!(
            "{} doesn't match the release's SHA-256: not installed",
            printable(&rel.name, 80)
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn versions_read_like_the_python_companion_reads_them() {
        for (text, want) in [
            ("v1.2.3", Some((1, 2, 3, 1))),
            ("V1.2", Some((1, 2, 0, 1))),
            ("1.2.3-rc1", Some((1, 2, 3, 0))),
            ("1.2.3+build.7", Some((1, 2, 3, 1))),
            ("1.2.3-rc.1+x", Some((1, 2, 3, 0))),
            ("  0.3.17 ", Some((0, 3, 17, 1))),
            ("999999.0.1", Some((999999, 0, 1, 1))),
            ("1", None),
            ("1.2.3.4", None),
            ("1.2.3-", None),
            ("1.2.x", None),
            ("1000000.0", None),
            ("v", None),
            ("", None),
            ("latest", None),
            ("1.2.3 beta", None),
        ] {
            assert_eq!(parse_version(text), want, "{text:?}");
        }
    }

    #[test]
    fn newer_means_strictly_and_never_on_a_guess() {
        let n = |a, b| is_newer(Some(a), Some(b));
        assert!(n("v0.3.18", "0.3.17"));
        assert!(n("1.0", "0.9.9"));
        assert!(!n("0.3.17", "0.3.17"));
        assert!(!n("0.3.16", "0.3.17"));
        assert!(
            !n("1.2.3-rc1", "1.2.3"),
            "a pre-release is not newer than its release"
        );
        assert!(n("1.2.3", "1.2.3-rc1"));
        assert!(
            !n("1.2.3-rc2", "1.2.3-rc1"),
            "equal pre-releases are not newer than each other"
        );
        assert!(!n("junk", "0.1.0") && !n("0.2.0", "junk"));
        assert!(!is_newer(None, Some("0.1.0")) && !is_newer(Some("0.2.0"), None));
    }

    #[test]
    fn only_githubs_own_https_hosts_are_reached() {
        assert!(allowed_start(
            "https://github.com/o/r/releases/download/v1/x.bin"
        ));
        assert!(allowed_start("https://API.github.com/repos/o/r/releases"));
        assert!(allowed_start("https://api.github.com:443/x"));
        for url in [
            "http://github.com/x",
            "https://github.com.evil.example/x",
            "https://evil.example/github.com",
            "https://user@github.com/x",
            "https://github.com@evil.example/x",
            "https://github.com:8443/x",
            "https://github.com\\@evil.example/x",
            "https://objects.githubusercontent.com/x",
            "ftp://github.com/x",
            "github.com/x",
            "",
        ] {
            assert!(!allowed_start(url), "{url}");
        }
        assert!(allowed_redirect("https://objects.githubusercontent.com/x"));
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/x"
        ));
        assert!(!allowed_redirect(
            "https://githubusercontent.com.evil.example/x"
        ));
        assert!(!allowed_redirect("http://objects.githubusercontent.com/x"));
        assert!(is_api_url(
            "https://api.github.com/repos/o/r/releases/assets/1"
        ));
        assert!(!is_api_url("https://github.com/x"));
    }

    const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    #[test]
    fn a_checksum_line_must_name_the_file() {
        let s = |t: &str, sole| sha_from(t, "bureau.bin", sole);
        assert_eq!(s(&format!("{H1}  bureau.bin"), false), Ok(Some(H1.into())));
        assert_eq!(s(&format!("{H1} *bureau.bin"), false), Ok(Some(H1.into())));
        assert_eq!(
            s(&format!("bureau.bin: {}", H1.to_uppercase()), false),
            Ok(Some(H1.into()))
        );
        assert_eq!(s(&format!("{H1}  other.bin"), false), Ok(None));
        assert_eq!(
            s(&format!("{H1}  mybureau.bin"), false),
            Ok(None),
            "part of a longer name"
        );
        assert_eq!(s(&format!("{H1}  bureau.bin.sig"), false), Ok(None));
        assert_eq!(
            s(H1, false),
            Ok(None),
            "a bare hash is about nothing in particular"
        );
        assert_eq!(s(H1, true), Ok(Some(H1.into())));
        assert_eq!(s(&format!("SHA256: {H1}"), true), Ok(Some(H1.into())));
        assert_eq!(s(&format!("sha-256 = {H1}"), true), Ok(Some(H1.into())));
        assert_eq!(
            s(&format!("{H1}0"), true),
            Ok(None),
            "65 digits is not a SHA-256"
        );
        assert_eq!(s("no hashes here", true), Ok(None));
        assert_eq!(
            s(&format!("{H1}  bureau.bin\n{H1}  bureau.bin"), false),
            Ok(Some(H1.into()))
        );
        assert!(
            s(&format!("{H1}  bureau.bin\n{H2}  bureau.bin"), false).is_err(),
            "two different answers"
        );
    }

    #[test]
    fn a_checksum_file_is_read_in_every_common_shape() {
        for text in [
            format!("{H1}  bureau.bin\n"),
            format!("{H1} *bureau.bin"),
            format!("SHA256 (bureau.bin) = {H1}"),
            format!("sha-256(bureau.bin)={H1}"),
            format!("bureau.bin : {H1}"),
            format!("sha256: {H1}"),
            format!("{H1}\n"),
            format!("\n{H1}  Bureau.BIN\r\n"),
        ] {
            assert_eq!(
                sidecar_sha(&text, "bureau.bin").as_deref(),
                Ok(H1),
                "{text:?}"
            );
        }
        assert!(sidecar_sha("nothing", "bureau.bin").is_err());
        assert!(sidecar_sha(&format!("{H1}  other.bin"), "bureau.bin").is_err());
        assert!(
            sidecar_sha(&format!("{H1}  bureau.bin\n{H2}"), "bureau.bin").is_err(),
            "conflict"
        );
    }

    fn asset(name: &str, size: u64) -> Value {
        json!({
            "name": name,
            "size": size,
            "browser_download_url": format!("https://github.com/o/r/releases/download/v1/{name}"),
            "url": format!("https://api.github.com/repos/o/r/releases/assets/{}", name.len()),
        })
    }

    fn release(tag: &str, assets: Vec<Value>) -> Value {
        json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": assets, "html_url": format!("https://github.com/o/r/releases/tag/{tag}")})
    }

    fn is_bin(name: &str) -> bool {
        name == "bureau.bin"
    }

    #[test]
    fn a_release_is_read_with_the_digest_github_gives() {
        let mut a = asset("bureau.bin", 1000);
        a["digest"] = json!(format!("sha256:{}", H1.to_uppercase()));
        let (rel, sidecars) =
            parse_release(&release("v0.3.18", vec![a]), &is_bin, "bureau.bin").unwrap();
        assert_eq!(
            (rel.tag.as_str(), rel.version.as_str(), rel.size),
            ("v0.3.18", "0.3.18", 1000)
        );
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        assert_eq!(
            rel.api_url,
            "https://api.github.com/repos/o/r/releases/assets/10"
        );
        assert_eq!(rel.page, "https://github.com/o/r/releases/tag/v0.3.18");
        assert!(sidecars.is_empty());
    }

    #[test]
    fn a_digest_that_is_not_a_sha256_is_refused() {
        for d in [
            json!("md5:abcd"),
            json!("sha256:xyz"),
            json!(5),
            json!(format!("sha256:{H1}0")),
        ] {
            let mut a = asset("bureau.bin", 10);
            a["digest"] = d;
            let e = parse_release(&release("v1.0.0", vec![a]), &is_bin, "bureau.bin").unwrap_err();
            assert!(matches!(e, ReleaseError::Bad(_)), "{e:?}");
        }
        let mut a = asset("bureau.bin", 10);
        a["digest"] = json!("");
        assert!(
            parse_release(&release("v1.0.0", vec![a]), &is_bin, "x")
                .unwrap()
                .0
                .sha256
                .is_none()
        );
    }

    #[test]
    fn without_a_digest_the_sidecar_is_fetched_then_the_notes_are_read() {
        let r = release(
            "v1.0.0",
            vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)],
        );
        let (rel, sidecars) = parse_release(&r, &is_bin, "bureau.bin").unwrap();
        assert!(rel.sha256.is_none());
        assert_eq!(sidecars.len(), 1);
        assert!(sidecars[0].0.ends_with("bureau.sha256"));
        let mut notes = release("v1.0.0", vec![asset("bureau.bin", 10)]);
        notes["body"] = json!(format!("Changes\n{H1}  bureau.bin\n"));
        assert_eq!(
            parse_release(&notes, &is_bin, "x")
                .unwrap()
                .0
                .sha256
                .as_deref(),
            Some(H1)
        );
        // Notes of a release with other files can only speak for this one by naming it.
        let mut many = release(
            "v1.0.0",
            vec![asset("bureau.bin", 10), asset("other.zip", 3)],
        );
        many["body"] = json!(H1);
        assert!(
            parse_release(&many, &is_bin, "x")
                .unwrap()
                .0
                .sha256
                .is_none()
        );
        let mut sole = release("v1.0.0", vec![asset("bureau.bin", 10)]);
        sole["body"] = json!(H1);
        assert_eq!(
            parse_release(&sole, &is_bin, "x")
                .unwrap()
                .0
                .sha256
                .as_deref(),
            Some(H1)
        );
    }

    #[test]
    fn a_release_that_cannot_be_used_says_why() {
        let none = |r: Value| parse_release(&r, &is_bin, "bureau.bin").unwrap_err();
        assert!(
            matches!(none(release("v1.0.0", vec![asset("x.zip", 1)])), ReleaseError::NoRelease(m) if m.contains("no bureau.bin"))
        );
        let mut draft = release("v1.0.0", vec![asset("bureau.bin", 1)]);
        draft["draft"] = json!(true);
        assert!(matches!(none(draft), ReleaseError::NoRelease(_)));
        let mut pre = release("v1.0.0", vec![asset("bureau.bin", 1)]);
        pre["prerelease"] = json!(true);
        assert!(matches!(none(pre), ReleaseError::NoRelease(_)));
        assert!(
            matches!(none(release("nightly", vec![asset("bureau.bin", 1)])), ReleaseError::Bad(m) if m.contains("isn't a version"))
        );
        let mut off = asset("bureau.bin", 1);
        off["browser_download_url"] = json!("https://evil.example/bureau.bin");
        assert!(
            matches!(none(release("v1.0.0", vec![off])), ReleaseError::Bad(m) if m.contains("isn't on GitHub"))
        );
        assert!(matches!(none(json!([])), ReleaseError::Bad(_)));
    }

    #[test]
    fn the_highest_version_wins_whatever_the_order() {
        let list = json!([
            release("v0.3.17", vec![asset("bureau.bin", 1)]),
            release("v0.3.19", vec![asset("Bureau-Setup-0.3.19.exe", 1)]),
            release("v0.3.18", vec![asset("bureau.bin", 1)]),
            {"tag_name": "v9.9.9", "prerelease": true, "assets": [asset("bureau.bin", 1)]},
            {"tag_name": "v8.8.8", "draft": true, "assets": [asset("bureau.bin", 1)]},
        ]);
        assert_eq!(
            text_of(pick(&list, &is_bin, "bureau.bin").unwrap(), "tag_name"),
            "v0.3.18"
        );
        let only_junk = json!([release("nightly", vec![asset("bureau.bin", 1)])]);
        assert!(matches!(
            pick(&only_junk, &is_bin, "x"),
            Err(ReleaseError::Bad(_))
        ));
        let nothing = json!([release("v1.0.0", vec![asset("x.zip", 1)])]);
        assert!(matches!(
            pick(&nothing, &is_bin, "x"),
            Err(ReleaseError::NoRelease(_))
        ));
        assert!(matches!(
            pick(&json!([]), &is_bin, "x"),
            Err(ReleaseError::NoRelease(_))
        ));
        assert!(matches!(
            pick(&json!({}), &is_bin, "x"),
            Err(ReleaseError::Bad(_))
        ));
    }

    type Call = (String, Vec<(String, String)>, usize);

    /// What a test GitHub says: url -> body or status, and every call made.
    #[derive(Default)]
    struct Fake {
        answers: HashMap<String, Result<Vec<u8>, GetError>>,
        calls: Mutex<Vec<Call>>,
    }

    impl Fake {
        fn with(mut self, url: &str, body: Result<Vec<u8>, GetError>) -> Self {
            self.answers.insert(url.to_string(), body);
            self
        }
    }

    impl Get for Fake {
        fn get<'a>(
            &'a self,
            url: &'a str,
            headers: &'a [(&'a str, String)],
            max_bytes: usize,
            _t: Duration,
        ) -> Fetched<'a> {
            self.calls.lock().unwrap().push((
                url.to_string(),
                headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.clone()))
                    .collect(),
                max_bytes,
            ));
            let answer = self
                .answers
                .get(url)
                .cloned()
                .unwrap_or(Err(GetError::Status(404)));
            Box::pin(async move { answer })
        }
    }

    const LIST: &str = "https://api.github.com/repos/o/r/releases?per_page=30";

    fn listing(releases: Vec<Value>) -> Result<Vec<u8>, GetError> {
        Ok(serde_json::to_vec(&releases).unwrap())
    }

    #[tokio::test]
    async fn the_latest_release_is_asked_for_with_the_token_to_the_api_only() {
        let mut a = asset("bureau.bin", 10);
        a["digest"] = json!(format!("sha256:{H1}"));
        let fake = Fake::default().with(LIST, listing(vec![release("v0.3.18", vec![a])]));
        let rel = latest(&fake, "o/r", "ghp_secret", &is_bin, "bureau.bin")
            .await
            .unwrap();
        assert_eq!(rel.tag, "v0.3.18");
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (url, headers, max) = &calls[0];
        assert_eq!(url, LIST);
        assert_eq!(*max, MAX_LIST_BYTES);
        assert!(headers.contains(&("Authorization".into(), "Bearer ghp_secret".into())));
        assert!(headers.contains(&("X-GitHub-Api-Version".into(), "2022-11-28".into())));
    }

    #[tokio::test]
    async fn no_token_means_no_authorization_header() {
        let fake = Fake::default().with(LIST, listing(vec![]));
        let _ = latest(&fake, "o/r", "", &is_bin, "x").await;
        assert!(
            !fake.calls.lock().unwrap()[0]
                .1
                .iter()
                .any(|(n, _)| n == "Authorization")
        );
    }

    #[tokio::test]
    async fn a_repository_without_releases_is_not_an_error_to_report_loudly() {
        let fake = Fake::default().with(LIST, Err(GetError::Status(404)));
        assert!(matches!(
            latest(&fake, "o/r", "", &is_bin, "x").await,
            Err(ReleaseError::NoRelease(_))
        ));
        let fake = Fake::default().with(LIST, listing(vec![]));
        assert!(matches!(
            latest(&fake, "o/r", "", &is_bin, "x").await,
            Err(ReleaseError::NoRelease(_))
        ));
        let fake = Fake::default().with(LIST, Err(GetError::Status(500)));
        assert!(
            matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::Bad(m)) if m.contains("500"))
        );
        let fake = Fake::default().with(LIST, Ok(b"<html>".to_vec()));
        assert!(
            matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::Bad(m)) if m.contains("JSON"))
        );
    }

    #[tokio::test]
    async fn a_repo_that_is_not_owner_slash_name_is_refused_before_any_request() {
        let fake = Fake::default();
        for repo in ["", "o", "o/r/x", "o r/x", "../x", "o/r?x=1", "o/"] {
            assert!(
                matches!(
                    latest(&fake, repo, "", &is_bin, "x").await,
                    Err(ReleaseError::Bad(_))
                ),
                "{repo:?}"
            );
        }
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_sidecar_checksum_is_fetched_and_checked_against_the_digest() {
        let r = release(
            "v1.0.0",
            vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)],
        );
        let side = "https://github.com/o/r/releases/download/v1/bureau.sha256";
        let fake = Fake::default()
            .with(LIST, listing(vec![r]))
            .with(side, Ok(format!("{H1}  bureau.bin\n").into_bytes()));
        let rel = latest(&fake, "o/r", "", &is_bin, "bureau.bin")
            .await
            .unwrap();
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        // With a token the sidecar goes through the API, like the file itself.
        let fake = Fake::default()
            .with(
                LIST,
                listing(vec![release(
                    "v1.0.0",
                    vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)],
                )]),
            )
            .with(
                "https://api.github.com/repos/o/r/releases/assets/13",
                Ok(H1.as_bytes().to_vec()),
            );
        let rel = latest(&fake, "o/r", "tok", &is_bin, "bureau.bin")
            .await
            .unwrap();
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        assert!(
            fake.calls.lock().unwrap()[1]
                .1
                .contains(&("Accept".into(), "application/octet-stream".into()))
        );
        // A sidecar that can't be read is an error, not a missing checksum.
        let fake = Fake::default().with(
            LIST,
            listing(vec![release(
                "v1.0.0",
                vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)],
            )]),
        );
        assert!(
            latest(&fake, "o/r", "", &is_bin, "bureau.bin")
                .await
                .is_err()
        );
    }

    fn rel_for(data: &[u8]) -> Release {
        Release {
            tag: "v1.0.0".into(),
            version: "1.0.0".into(),
            name: "bureau.bin".into(),
            url: "https://github.com/o/r/releases/download/v1/bureau.bin".into(),
            size: data.len() as u64,
            sha256: Some(crate::ota::sha256_hex(data)),
            api_url: "https://api.github.com/repos/o/r/releases/assets/9".into(),
            page: String::new(),
        }
    }

    #[tokio::test]
    async fn a_download_is_checked_for_size_and_hash() {
        let data = b"firmware bytes".to_vec();
        let rel = rel_for(&data);
        let ok = Fake::default().with(&rel.url, Ok(data.clone()));
        assert_eq!(
            download(&ok, &rel, "", 1 << 20, Duration::from_secs(5))
                .await
                .unwrap(),
            data
        );
        assert_eq!(
            ok.calls.lock().unwrap()[0].2,
            data.len() + 4096,
            "capped at the published size plus slack"
        );
        for wrong in [
            b"firmware byte".to_vec(),
            b"firmware bytez".to_vec(),
            vec![b'x'; 5000],
        ] {
            let fake = Fake::default().with(&rel.url, Ok(wrong));
            assert!(matches!(
                download(&fake, &rel, "", 1 << 20, Duration::from_secs(5)).await,
                Err(ReleaseError::Bad(_))
            ));
        }
        let mut nosha = rel.clone();
        nosha.sha256 = None;
        let same_size = Fake::default().with(&nosha.url, Ok(b"FIRMWARE BYTES".to_vec()));
        assert!(
            download(&same_size, &nosha, "", 1 << 20, Duration::from_secs(5))
                .await
                .is_ok(),
            "no hash known: size alone"
        );
    }

    #[tokio::test]
    async fn with_a_token_the_file_comes_through_the_api() {
        let data = b"firmware bytes".to_vec();
        let rel = rel_for(&data);
        let fake = Fake::default().with(&rel.api_url, Ok(data.clone()));
        download(&fake, &rel, "tok", 1 << 20, Duration::from_secs(5))
            .await
            .unwrap();
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls[0].0, rel.api_url);
        assert!(
            calls[0]
                .1
                .contains(&("Authorization".into(), "Bearer tok".into()))
        );
    }

    #[tokio::test]
    async fn the_cap_is_the_callers_when_it_is_smaller() {
        let data = vec![7u8; 100];
        let rel = rel_for(&data);
        let fake = Fake::default().with(&rel.url, Ok(data));
        let _ = download(&fake, &rel, "", 50, Duration::from_secs(5)).await;
        assert_eq!(fake.calls.lock().unwrap()[0].2, 50);
    }

    #[test]
    fn a_checksum_line_with_a_multibyte_character_at_byte_64_is_no_panic() {
        // 63 hex digits, then a two-byte character straddling byte 64, then more text.
        let line = format!("{}\u{e9} bureau.bin", "a".repeat(63));
        assert!(line.len() > 64 && !line.is_char_boundary(64));
        assert_eq!(sidecar_line(&line, "bureau.bin"), None);
        assert_eq!(sha_from(&line, "bureau.bin", true), Ok(None));
        let ok = format!("{}  *bureau.bin", "ab".repeat(32));
        assert_eq!(sidecar_line(&ok, "bureau.bin"), Some("ab".repeat(32)));
    }

    #[tokio::test]
    async fn a_size_near_the_top_of_u64_is_no_overflow() {
        let data = vec![1u8; 10];
        let mut rel = rel_for(&data);
        rel.sha256 = None;
        for size in [u64::MAX, u64::MAX - 100, u64::MAX - SLACK_BYTES + 1] {
            rel.size = size;
            let fake = Fake::default().with(&rel.url, Ok(data.clone()));
            let e = download(&fake, &rel, "", 1 << 20, Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(matches!(e, ReleaseError::Bad(_)), "{size}: {e:?}");
            assert_eq!(
                fake.calls.lock().unwrap()[0].2,
                1 << 20,
                "the caller's cap holds"
            );
        }
    }

    #[tokio::test]
    async fn a_file_name_with_control_characters_is_printed_without_them() {
        let data = b"abcdef".to_vec();
        let mut rel = rel_for(&data);
        rel.name = "bureau.bin\x1b[2J\nFORGED".into();
        rel.size = 3; // not what arrives: the error names the file
        let fake = Fake::default().with(&rel.url, Ok(data));
        let e = download(&fake, &rel, "", 1 << 20, Duration::from_secs(5))
            .await
            .unwrap_err();
        let text = e.to_string();
        assert!(text.contains("bureau.bin"), "{text}");
        assert!(!text.contains(['\x1b', '\n']), "{text:?}");
    }
}
