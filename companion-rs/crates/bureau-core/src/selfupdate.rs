//! The companion's own update from GitHub Releases: ask first, never silent (selfupdate.py),
//! with the one thing the Python companion lacked: a pinned publisher.
//!
//! The Python companion verified an Authenticode signer it had no value for, so in practice it
//! installed nothing (or, with `BUREAU_ALLOW_UNSIGNED_UPDATE`, anything GitHub served). Here the
//! trust anchor is an Ed25519 public key compiled into the program (`PUBLISHER_KEY`, set at
//! build time from `BUREAU_RELEASE_PUBKEY`). A release is installable only if it carries
//!
//! - `release-manifest.json`: `{"v":1,"tag":"v0.4.0","asset":"Bureau-Setup-0.4.0.exe","size":N,"sha256":"<hex>"}`
//! - `release-manifest.json.sig`: the Ed25519 signature of those exact bytes, base64
//!
//! and the manifest names the installer that was downloaded, byte for byte. GitHub's own digest
//! is never what is trusted: whoever can publish to the repository without the private key
//! (a stolen GitHub token, a compromised account) can't make this program run their file.
//!
//! The installer's interface (what stage F's NSIS installer must honour): the file is named
//! `Bureau-Setup-<version>.exe` and is started as `Bureau-Setup-<version>.exe /S /UPDATE=1`:
//! `/S` silent, `/UPDATE=1` close a running Bureau, then start the tray again. It writes
//! `installed.marker` next to `Bureau.exe`; only a program that has that file beside it updates
//! itself (a cargo build or a copied exe is told to update its own way).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::atomic;
use crate::releases::{self, Get, Release, ReleaseError};
use crate::tls::sha256_hex;

pub const MAX_BYTES: usize = 300 * 1024 * 1024;
pub const MANIFEST_NAME: &str = "release-manifest.json";
pub const SIGNATURE_NAME: &str = "release-manifest.json.sig";
pub const MARKER_FILE: &str = "installed.marker";
pub const STATE_FILE: &str = "update-state.json";
pub const INSTALLER_ARGS: [&str; 2] = ["/S", "/UPDATE=1"];
pub const UPDATE_HINT: &str =
    "this copy of Bureau wasn't installed by its installer: update it the way you installed it";
pub const NO_PUBLISHER: &str = "this build has no release key compiled in (BUREAU_RELEASE_PUBKEY), so it can't check who published an update; download the installer from the release page";
const MANIFEST_LIMIT: usize = 4096;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// The publisher's Ed25519 public key (64 hex digits), fixed when this program was built.
/// There is deliberately no run-time way to change it: an environment variable or a file would
/// be one more thing an attacker who could already write to this computer could use to make an
/// update of their choosing look genuine.
pub const PUBLISHER_KEY: Option<&str> = option_env!("BUREAU_RELEASE_PUBKEY");

pub fn publisher_key() -> Option<[u8; 32]> {
    parse_key(PUBLISHER_KEY?)
}

pub fn parse_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Release(#[from] ReleaseError),
    #[error("{0}")]
    Refused(String),
    #[error("couldn't prepare or start the installer ({0})")]
    Io(String),
}

fn refuse<T>(text: impl Into<String>) -> Result<T, UpdateError> {
    Err(UpdateError::Refused(text.into()))
}

pub fn is_installer(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.len() > "bureau-setup-.exe".len()
        && lower.starts_with("bureau-setup-")
        && lower.ends_with(".exe")
}

/// The name is a plain file name: no folder, no drive, no stream.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && name != "." && name != ".."
}

// ---- state -----------------------------------------------------------------------------

pub fn load_state(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

pub fn skip_version(dir: &Path, version: &str) -> std::io::Result<()> {
    let mut state = load_state(dir);
    state["skipped"] = Value::from(version);
    atomic::write(&dir.join(STATE_FILE), state.to_string().as_bytes())
}

// ---- asking GitHub ---------------------------------------------------------------------

/// An Offer when a strictly newer, not skipped release with an installer exists. Downloads
/// nothing. None when there is nothing to offer.
pub async fn check(
    get: &dyn Get,
    repo: &str,
    token: &str,
    current: &str,
    skipped: Option<&str>,
) -> Result<Option<Release>, UpdateError> {
    let offer = match releases::latest(get, repo, token, &is_installer, "installer").await {
        Ok(o) => o,
        Err(ReleaseError::NoRelease(_)) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !releases::is_newer(Some(&offer.version), Some(current))
        || skipped == Some(offer.version.as_str())
    {
        return Ok(None);
    }
    Ok(Some(offer))
}

// ---- the signed manifest ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub tag: String,
    pub asset: String,
    pub size: u64,
    pub sha256: String,
}

/// Strict standard base64 (RFC 4648, padded) through the `base64` crate. Whitespace anywhere
/// (a trailing newline, a wrapped line) is dropped first, as the signature file may carry it; after
/// that `STANDARD` refuses a character outside the alphabet, a missing or misplaced `=`, anything
/// after the padding, and non-zero trailing bits.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact)
        .ok()
}

/// The manifest, if `signature` (base64) is `key`'s signature of exactly these bytes and the
/// bytes say what a manifest says.
pub fn verify_manifest(
    key: &[u8; 32],
    manifest: &[u8],
    signature_b64: &str,
) -> Result<Manifest, UpdateError> {
    let Some(sig) = base64_decode(signature_b64).filter(|s| s.len() == 64) else {
        return refuse("the release's signature file is not an Ed25519 signature");
    };
    let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key);
    if key.verify(manifest, &sig).is_err() {
        return refuse("the release is not signed by Bureau's publisher key: not installed");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(manifest) else {
        return refuse("the signed release manifest isn't JSON");
    };
    let text = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
    let version_ok = obj.get("v").and_then(Value::as_u64) == Some(1);
    let (Some(tag), Some(asset), Some(sha256), Some(size)) = (
        text("tag"),
        text("asset"),
        text("sha256"),
        obj.get("size").and_then(Value::as_u64),
    ) else {
        return refuse("the signed release manifest is incomplete");
    };
    let sha_ok = sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !version_ok
        || !sha_ok
        || size == 0
        || !plain_name(&asset)
        || releases::parse_version(&tag).is_none()
    {
        return refuse("the signed release manifest has values that can't be used");
    }
    Ok(Manifest {
        tag,
        asset,
        size,
        sha256,
    })
}

async fn small_file(
    get: &dyn Get,
    repo: &str,
    token: &str,
    name: &'static str,
    tag: &str,
) -> Result<Vec<u8>, UpdateError> {
    let file = releases::latest(get, repo, token, &move |n| n == name, name).await?;
    if file.tag != tag {
        return refuse(format!("{name} belongs to release {}, not {tag}", file.tag));
    }
    Ok(releases::download(get, &file, token, MANIFEST_LIMIT, DOWNLOAD_TIMEOUT).await?)
}

/// The signed manifest of the release `offer` came from.
pub async fn signed_manifest(
    get: &dyn Get,
    repo: &str,
    token: &str,
    key: &[u8; 32],
    offer: &Release,
) -> Result<Manifest, UpdateError> {
    let manifest = small_file(get, repo, token, MANIFEST_NAME, &offer.tag).await?;
    let signature = small_file(get, repo, token, SIGNATURE_NAME, &offer.tag).await?;
    let signature = String::from_utf8(signature)
        .map_err(|_| UpdateError::Refused("the release's signature file is not text".into()))?;
    let m = verify_manifest(key, &manifest, &signature)?;
    if m.tag != offer.tag || m.asset != offer.name {
        return refuse(format!(
            "the signed manifest is for {} {}, not {} {}",
            m.tag, m.asset, offer.tag, offer.name
        ));
    }
    Ok(m)
}

// ---- signing (the publisher's side) ---------------------------------------------------

/// A new Ed25519 key: its PKCS#8 private bytes (to keep secret, offline) and the 32-byte public
/// key to compile in as `BUREAU_RELEASE_PUBKEY` (as hex).
pub fn generate_key() -> Result<(Vec<u8>, [u8; 32]), UpdateError> {
    use ring::signature::KeyPair;
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
        .map_err(|_| UpdateError::Refused("couldn't generate a key".into()))?;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| UpdateError::Refused("couldn't read the key just generated".into()))?;
    let mut public = [0u8; 32];
    public.copy_from_slice(pair.public_key().as_ref());
    Ok((pkcs8.as_ref().to_vec(), public))
}

/// The two files a release needs next to its installer: the manifest and its signature
/// (base64). `installer` is the file that will be attached; the manifest names it by size and hash.
pub fn sign_release(
    pkcs8: &[u8],
    tag: &str,
    asset: &str,
    installer: &[u8],
) -> Result<(Vec<u8>, String), UpdateError> {
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| UpdateError::Refused("that isn't an Ed25519 private key (PKCS#8)".into()))?;
    if releases::parse_version(tag).is_none()
        || !is_installer(asset)
        || !plain_name(asset)
        || installer.is_empty()
    {
        return refuse(
            "a release needs a version tag (v1.2.3), an installer named Bureau-Setup-<version>.exe, and the installer's bytes",
        );
    }
    let manifest = serde_json::json!({"v": 1, "tag": tag, "asset": asset, "size": installer.len(), "sha256": sha256_hex(installer)})
        .to_string()
        .into_bytes();
    let signature = crate::tls::base64_encode(pair.sign(&manifest).as_ref());
    Ok((manifest, signature))
}

// ---- installing (only after a yes) -----------------------------------------------------

/// True when a file called `installed.marker` is beside the running program.
pub fn is_installed_build(exe: &Path) -> bool {
    exe.parent().is_some_and(|d| d.join(MARKER_FILE).is_file())
}

pub fn installer_command(path: &Path) -> (PathBuf, Vec<String>) {
    (
        path.to_path_buf(),
        INSTALLER_ARGS.iter().map(|a| a.to_string()).collect(),
    )
}

/// How the installer is started: an argv, never a shell. Tests pass their own.
pub type Launch<'a> = &'a (dyn Fn(&Path, &[String]) -> std::io::Result<()> + Sync);

#[rustfmt::skip] // the test below looks for this exact call: an argv, never a shell
pub fn spawn(path: &Path, args: &[String]) -> std::io::Result<()> {
    std::process::Command::new(path).args(args).spawn().map(|_| ())
}

/// A new folder only this user can enter (0700 where that means something; on Windows the
/// per-user temporary folder is already private to the account).
fn staging_dir(parent: &Path) -> std::io::Result<PathBuf> {
    for n in 0..100 {
        let dir = parent.join(format!("bureau-update-{}-{n}", std::process::id()));
        #[allow(unused_mut)] // only unix sets a mode
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free staging folder"))
}

/// Opens the staged installer for reading. On Windows, other programs may not write to it or
/// delete it for as long as the handle lives (read-only sharing), so what was read through the
/// handle is what the system then runs.
fn open_held(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    options.open(path)
}

/// Stage the installer, then check the file on disk (not the downloaded copy) against the
/// signed manifest while holding it, and start it before letting go: there is no moment between
/// the check and the start when another program could swap the file.
fn stage_and_start(
    data: &[u8],
    manifest: &Manifest,
    dest: &Path,
    launch: Launch<'_>,
) -> Result<(), UpdateError> {
    use std::io::Read;
    let io = |e: std::io::Error| UpdateError::Io(e.kind().to_string());
    atomic::write(dest, data).map_err(io)?;
    let mut held = open_held(dest).map_err(io)?;
    let mut staged = Vec::new();
    (&mut held)
        .take(manifest.size.saturating_add(1))
        .read_to_end(&mut staged)
        .map_err(io)?;
    if staged.len() as u64 != manifest.size || sha256_hex(&staged) != manifest.sha256 {
        return refuse("the installer changed on disk before it could be started: not installed");
    }
    let (path, args) = installer_command(dest);
    let started = launch(&path, &args).map_err(io);
    drop(held);
    started
}

/// Verify, download, check, and start the installer. Everything is checked before a byte is
/// written to disk, and nothing is started that was not.
#[allow(clippy::too_many_arguments)] // the callers and tests pass the pieces separately
pub async fn install(
    get: &dyn Get,
    repo: &str,
    token: &str,
    key: Option<&[u8; 32]>,
    offer: &Release,
    exe: &Path,
    tmp: &Path,
    launch: Launch<'_>,
) -> Result<PathBuf, UpdateError> {
    if !is_installed_build(exe) {
        return refuse(UPDATE_HINT);
    }
    let Some(key) = key else {
        return refuse(NO_PUBLISHER);
    };
    if !is_installer(&offer.name) || !plain_name(&offer.name) {
        return refuse("bad asset name");
    }
    let manifest = signed_manifest(get, repo, token, key, offer).await?;
    let max = MAX_BYTES.min(
        usize::try_from(manifest.size)
            .unwrap_or(usize::MAX)
            .saturating_add(4096),
    );
    let data = releases::download(get, offer, token, max, DOWNLOAD_TIMEOUT).await?;
    if data.len() as u64 != manifest.size || sha256_hex(&data) != manifest.sha256 {
        return refuse("the installer is not the one the publisher signed: not installed");
    }
    let staging = staging_dir(tmp).map_err(|e| UpdateError::Io(e.to_string()))?;
    let dest = staging.join(&offer.name);
    if let Err(e) = stage_and_start(&data, &manifest, &dest, launch) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::{Fetched, GetError};
    use crate::tls::hex;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn keypair() -> Ed25519KeyPair {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    fn b64(bytes: &[u8]) -> String {
        crate::tls::base64_encode(bytes)
    }

    fn manifest_json(tag: &str, asset: &str, installer: &[u8]) -> Vec<u8> {
        serde_json::json!({"v": 1, "tag": tag, "asset": asset, "size": installer.len(), "sha256": sha256_hex(installer)})
            .to_string()
            .into_bytes()
    }

    fn pubkey(k: &Ed25519KeyPair) -> [u8; 32] {
        k.public_key().as_ref().try_into().unwrap()
    }

    #[test]
    fn what_the_publisher_signs_is_what_a_companion_accepts() {
        let (private, public) = generate_key().unwrap();
        assert_eq!(
            parse_key(&hex(&public)),
            Some(public),
            "the printed key is the one to compile in"
        );
        let (manifest, signature) =
            sign_release(&private, "v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer").unwrap();
        let got = verify_manifest(&public, &manifest, &signature).unwrap();
        assert_eq!(
            (got.tag.as_str(), got.asset.as_str(), got.size),
            ("v0.4.0", "Bureau-Setup-0.4.0.exe", 9)
        );
        let (_, other_public) = generate_key().unwrap();
        assert!(verify_manifest(&other_public, &manifest, &signature).is_err());
        // Nothing unusable gets signed.
        assert!(sign_release(&private, "latest", "Bureau-Setup-0.4.0.exe", b"x").is_err());
        assert!(sign_release(&private, "v1.0.0", "evil.exe", b"x").is_err());
        assert!(sign_release(&private, "v1.0.0", "Bureau-Setup-1.0.0.exe", b"").is_err());
        assert!(sign_release(b"not a key", "v1.0.0", "Bureau-Setup-1.0.0.exe", b"x").is_err());
    }

    #[test]
    fn a_key_is_64_hex_digits() {
        assert_eq!(parse_key(&"ab".repeat(32)), Some([0xab; 32]));
        assert_eq!(
            parse_key(&format!(" {} \n", "AB".repeat(32))),
            Some([0xab; 32])
        );
        for bad in [
            "",
            "ab",
            &"ab".repeat(31),
            &"ab".repeat(33),
            &"zz".repeat(32),
        ] {
            assert_eq!(parse_key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn base64_reads_what_the_signer_writes() {
        for len in 0..70usize {
            let data: Vec<u8> = (0..len as u8).map(|i| i.wrapping_mul(37)).collect();
            assert_eq!(base64_decode(&b64(&data)), Some(data), "{len}");
        }
        assert_eq!(base64_decode("QQ==\n"), Some(b"A".to_vec()));
        assert_eq!(
            base64_decode("QU JD"),
            Some(b"ABC".to_vec()),
            "whitespace is ignored"
        );
        assert_eq!(base64_decode("QQ$="), None);
        assert_eq!(base64_decode("QQ"), None, "padding is required");
        assert_eq!(
            base64_decode("QQ==QQ=="),
            None,
            "nothing may follow the padding"
        );
        assert_eq!(base64_decode("QR=="), None, "trailing bits must be zero");
    }

    #[test]
    fn installers_are_named_bureau_setup_version_exe() {
        for ok in [
            "Bureau-Setup-0.4.0.exe",
            "bureau-setup-1.0.exe",
            "BUREAU-SETUP-0.4.0-x64.EXE",
        ] {
            assert!(is_installer(ok), "{ok}");
        }
        for no in [
            "Bureau-Setup-.exe",
            "Bureau-Setup-0.4.0.msi",
            "bureau.bin",
            "xBureau-Setup-1.exe",
            "Bureau-Setup-1.exe.sig",
            "",
        ] {
            assert!(!is_installer(no), "{no}");
        }
        for odd in [
            "..\\x.exe",
            "a/b.exe",
            "C:x.exe",
            "x.exe:stream",
            "",
            "..",
            "a\0.exe",
        ] {
            assert!(!plain_name(odd), "{odd:?}");
        }
    }

    #[test]
    fn a_manifest_signed_by_the_publisher_is_believed() {
        let key = keypair();
        let m = manifest_json("v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer");
        let sig = b64(key.sign(&m).as_ref());
        let got = verify_manifest(&pubkey(&key), &m, &sig).unwrap();
        assert_eq!(got.tag, "v0.4.0");
        assert_eq!(got.asset, "Bureau-Setup-0.4.0.exe");
        assert_eq!(got.size, 9);
        assert_eq!(got.sha256, sha256_hex(b"installer"));
    }

    #[test]
    fn nothing_else_is_believed() {
        let (key, other) = (keypair(), keypair());
        let m = manifest_json("v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer");
        let sig = b64(key.sign(&m).as_ref());
        let refused = |r: Result<Manifest, UpdateError>| matches!(r, Err(UpdateError::Refused(_)));
        assert!(
            refused(verify_manifest(&pubkey(&other), &m, &sig)),
            "another publisher's key"
        );
        let mut tampered = m.clone();
        tampered[10] ^= 1;
        assert!(
            refused(verify_manifest(&pubkey(&key), &tampered, &sig)),
            "a changed manifest"
        );
        assert!(
            refused(verify_manifest(&pubkey(&key), &m, "")),
            "no signature"
        );
        assert!(
            refused(verify_manifest(&pubkey(&key), &m, "AAAA")),
            "a short signature"
        );
        assert!(
            refused(verify_manifest(&pubkey(&key), &m, &b64(&[0u8; 64]))),
            "a zero signature"
        );
        // Signed but wrong: still refused.
        for bad in [
            serde_json::json!({"v": 2, "tag": "v1.0.0", "asset": "a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "latest", "asset": "a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "..\\a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 0, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 1, "sha256": "A".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 1}),
            serde_json::json!([]),
        ] {
            let bytes = bad.to_string().into_bytes();
            assert!(
                refused(verify_manifest(
                    &pubkey(&key),
                    &bytes,
                    &b64(key.sign(&bytes).as_ref())
                )),
                "{bad}"
            );
        }
        assert!(refused(verify_manifest(
            &pubkey(&key),
            b"not json",
            &b64(key.sign(b"not json").as_ref())
        )));
    }

    // ---- a fake GitHub ------------------------------------------------------------------

    #[derive(Default)]
    struct Fake {
        answers: HashMap<String, Vec<u8>>,
        calls: Mutex<Vec<String>>,
    }

    impl Get for Fake {
        fn get<'a>(
            &'a self,
            url: &'a str,
            _h: &'a [(&'a str, String)],
            _m: usize,
            _t: Duration,
        ) -> Fetched<'a> {
            self.calls.lock().unwrap().push(url.to_string());
            let a = self.answers.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    const LIST: &str = "https://api.github.com/repos/o/r/releases?per_page=30";

    fn dl(tag: &str, name: &str) -> String {
        format!("https://github.com/o/r/releases/download/{tag}/{name}")
    }

    fn asset(tag: &str, name: &str, body: &[u8]) -> Value {
        serde_json::json!({"name": name, "size": body.len(), "browser_download_url": dl(tag, name),
                           "digest": format!("sha256:{}", sha256_hex(body))})
    }

    /// A repository whose newest release is `tag` with the installer, a manifest and its signature.
    fn world(key: &Ed25519KeyPair, tag: &str, installer: &[u8], manifest_for: &[u8]) -> Fake {
        let name = format!("Bureau-Setup-{}.exe", tag.trim_start_matches('v'));
        let manifest = manifest_json(tag, &name, manifest_for);
        let sig = b64(key.sign(&manifest).as_ref()).into_bytes();
        let rel = serde_json::json!({"tag_name": tag, "html_url": "https://github.com/o/r/releases/tag/x", "assets": [
            asset(tag, &name, installer), asset(tag, MANIFEST_NAME, &manifest), asset(tag, SIGNATURE_NAME, &sig)]});
        let mut f = Fake::default();
        f.answers
            .insert(LIST.into(), serde_json::to_vec(&vec![rel]).unwrap());
        f.answers.insert(dl(tag, &name), installer.to_vec());
        f.answers.insert(dl(tag, MANIFEST_NAME), manifest);
        f.answers.insert(dl(tag, SIGNATURE_NAME), sig);
        f
    }

    #[tokio::test]
    async fn only_a_newer_release_that_was_not_skipped_is_offered() {
        let key = keypair();
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        assert!(check(&f, "o/r", "", "0.3.0", None).await.unwrap().is_some());
        assert!(
            check(&f, "o/r", "", "0.4.0", None).await.unwrap().is_none(),
            "same version"
        );
        assert!(
            check(&f, "o/r", "", "0.5.0", None).await.unwrap().is_none(),
            "never a downgrade"
        );
        assert!(
            check(&f, "o/r", "", "0.3.0", Some("0.4.0"))
                .await
                .unwrap()
                .is_none(),
            "skipped"
        );
        assert!(
            check(&f, "o/r", "", "junk", None).await.unwrap().is_none(),
            "unreadable current: no guess"
        );
        assert!(
            check(&Fake::default(), "o/r", "", "0.3.0", None)
                .await
                .unwrap()
                .is_none(),
            "no releases"
        );
    }

    #[test]
    fn a_skipped_version_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_state(dir.path()), serde_json::json!({}));
        skip_version(dir.path(), "0.4.0").unwrap();
        assert_eq!(load_state(dir.path())["skipped"], "0.4.0");
        std::fs::write(dir.path().join(STATE_FILE), "[1,2]").unwrap();
        assert_eq!(
            load_state(dir.path()),
            serde_json::json!({}),
            "garbage is no state"
        );
    }

    fn installed_exe(dir: &Path) -> PathBuf {
        std::fs::write(dir.join(MARKER_FILE), "").unwrap();
        dir.join("Bureau.exe")
    }

    type Launched = Vec<(PathBuf, Vec<String>, Vec<u8>)>;
    struct Launches(Mutex<Launched>);

    impl Launches {
        fn new() -> Self {
            Self(Mutex::new(Vec::new()))
        }
        fn launch(&self) -> impl Fn(&Path, &[String]) -> std::io::Result<()> + Sync + '_ {
            |p, a| {
                self.0.lock().unwrap().push((
                    p.to_path_buf(),
                    a.to_vec(),
                    std::fs::read(p).unwrap(),
                ));
                Ok(())
            }
        }
    }

    async fn try_install(
        f: &Fake,
        key: Option<&[u8; 32]>,
        exe: &Path,
        tmp: &Path,
        l: &Launches,
    ) -> Result<PathBuf, UpdateError> {
        let offer = check(f, "o/r", "", "0.3.0", None).await.unwrap().unwrap();
        install(f, "o/r", "", key, &offer, exe, tmp, &l.launch()).await
    }

    #[tokio::test]
    async fn a_release_signed_by_the_publisher_is_installed_with_the_agreed_arguments() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer bytes", b"installer bytes");
        let l = Launches::new();
        let dest = try_install(
            &f,
            Some(&pubkey(&key)),
            &installed_exe(app.path()),
            tmp.path(),
            &l,
        )
        .await
        .unwrap();
        let launched = l.0.lock().unwrap();
        assert_eq!(launched.len(), 1);
        assert_eq!(launched[0].0, dest);
        assert_eq!(launched[0].1, ["/S", "/UPDATE=1"]);
        assert_eq!(launched[0].2, b"installer bytes");
        assert_eq!(dest.file_name().unwrap(), "Bureau-Setup-0.4.0.exe");
        assert!(dest.starts_with(tmp.path()));
    }

    #[tokio::test]
    async fn an_installer_the_publisher_did_not_sign_is_never_started() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // The manifest (and its signature) describe one file; the release carries another.
        let f = world(&key, "v0.4.0", b"evil installer!", b"installer bytes");
        let l = Launches::new();
        let e = try_install(
            &f,
            Some(&pubkey(&key)),
            &installed_exe(app.path()),
            tmp.path(),
            &l,
        )
        .await
        .unwrap_err();
        assert!(
            e.to_string().contains("not the one the publisher signed"),
            "{e}"
        );
        assert!(l.0.lock().unwrap().is_empty());
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "nothing was written either"
        );
    }

    #[tokio::test]
    async fn a_release_signed_by_somebody_else_is_never_started() {
        let (key, thief) = (keypair(), keypair());
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&thief, "v0.4.0", b"evil", b"evil");
        let l = Launches::new();
        let e = try_install(
            &f,
            Some(&pubkey(&key)),
            &installed_exe(app.path()),
            tmp.path(),
            &l,
        )
        .await
        .unwrap_err();
        assert!(
            e.to_string()
                .contains("not signed by Bureau's publisher key"),
            "{e}"
        );
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_release_without_a_manifest_is_never_started() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut f = world(&key, "v0.4.0", b"installer", b"installer");
        let name = "Bureau-Setup-0.4.0.exe";
        let rel = serde_json::json!({"tag_name": "v0.4.0", "assets": [asset("v0.4.0", name, b"installer")]});
        f.answers
            .insert(LIST.into(), serde_json::to_vec(&vec![rel]).unwrap());
        let l = Launches::new();
        assert!(
            try_install(
                &f,
                Some(&pubkey(&key)),
                &installed_exe(app.path()),
                tmp.path(),
                &l
            )
            .await
            .is_err()
        );
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_manifest_from_another_release_is_not_accepted() {
        // v0.4.0 has the installer only; an older v0.3.9 carries a (genuine) manifest and signature.
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let old = world(&key, "v0.3.9", b"old installer", b"old installer");
        let old_list: Vec<Value> = serde_json::from_slice(&old.answers[LIST]).unwrap();
        let new_rel = serde_json::json!({"tag_name": "v0.4.0", "assets": [asset("v0.4.0", "Bureau-Setup-0.4.0.exe", b"evil")]});
        let mut f = old;
        f.answers.insert(
            LIST.into(),
            serde_json::to_vec(&vec![new_rel, old_list[0].clone()]).unwrap(),
        );
        f.answers
            .insert(dl("v0.4.0", "Bureau-Setup-0.4.0.exe"), b"evil".to_vec());
        let l = Launches::new();
        let e = try_install(
            &f,
            Some(&pubkey(&key)),
            &installed_exe(app.path()),
            tmp.path(),
            &l,
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains("belongs to release v0.3.9"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_build_without_a_publisher_key_installs_nothing() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let l = Launches::new();
        let e = try_install(&f, None, &installed_exe(app.path()), tmp.path(), &l)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("BUREAU_RELEASE_PUBKEY"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
        let calls = f.calls.lock().unwrap().len();
        assert_eq!(
            calls, 1,
            "only the check asked GitHub anything: nothing was downloaded"
        );
    }

    #[tokio::test]
    async fn a_copy_that_the_installer_did_not_put_there_is_told_how_to_update() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let l = Launches::new();
        let e = try_install(
            &f,
            Some(&pubkey(&key)),
            &app.path().join("Bureau.exe"),
            tmp.path(),
            &l,
        )
        .await
        .unwrap_err();
        assert!(
            e.to_string().contains("wasn't installed by its installer"),
            "{e}"
        );
        assert!(!is_installed_build(&app.path().join("Bureau.exe")));
        assert!(is_installed_build(&installed_exe(app.path())));
    }

    #[tokio::test]
    async fn a_launch_that_fails_leaves_nothing_behind() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let offer = check(&f, "o/r", "", "0.3.0", None).await.unwrap().unwrap();
        let failing = |_: &Path, _: &[String]| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        };
        let e = install(
            &f,
            "o/r",
            "",
            Some(&pubkey(&key)),
            &offer,
            &installed_exe(app.path()),
            tmp.path(),
            &failing,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, UpdateError::Io(_)), "{e}");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_file_on_disk_is_checked_again_before_it_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let m = |body: &[u8]| Manifest {
            tag: "v1.0.0".into(),
            asset: "Bureau-Setup-1.0.0.exe".into(),
            size: body.len() as u64,
            sha256: sha256_hex(body),
        };
        let started = Mutex::new(0);
        let launch = |_: &Path, _: &[String]| {
            *started.lock().unwrap() += 1;
            Ok(())
        };
        let dest = dir.path().join("Bureau-Setup-1.0.0.exe");
        // What reaches the disk is not what the manifest describes: never started.
        let e = stage_and_start(b"other bytes", &m(b"signed bytes"), &dest, &launch).unwrap_err();
        assert!(matches!(e, UpdateError::Refused(_)), "{e}");
        assert_eq!(*started.lock().unwrap(), 0);
        stage_and_start(b"signed bytes", &m(b"signed bytes"), &dest, &launch).unwrap();
        assert_eq!(*started.lock().unwrap(), 1);
    }

    #[test]
    fn the_installer_is_started_as_an_argv_never_through_a_shell() {
        let (path, args) = installer_command(Path::new("C:/t/Bureau-Setup-0.4.0.exe"));
        assert_eq!(path, Path::new("C:/t/Bureau-Setup-0.4.0.exe"));
        assert_eq!(args, ["/S", "/UPDATE=1"]);
        let src = include_str!("selfupdate.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(code.contains("Command::new(path).args(args)"));
        for word in ["sh -c", "cmd /c", "cmd.exe", "powershell", "shell(true)"] {
            assert!(!code.to_lowercase().contains(word), "{word}");
        }
    }
}
