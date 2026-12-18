//! The publisher's side of the companion's signed releases: making the key and signing a
//! release's manifest. Only the dev tool (`examples/release_sign.rs`) and tests use it; it is
//! behind the `release-signing` feature, so the shipped companion (the `bureau` binary and the
//! tray app) carries only the verifier (`selfupdate::verify_manifest`).

use crate::releases;
use crate::selfupdate::{UpdateError, usable_installer_name};
use crate::tls::sha256_hex;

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
        || !usable_installer_name(asset, tag)
        || installer.is_empty()
    {
        return Err(UpdateError::Refused(
            "a release needs a version tag (v1.2.3), an installer named Bureau-Setup-<that version>.exe, and the installer's bytes".into(),
        ));
    }
    let manifest = serde_json::json!({"v": 1, "tag": tag, "asset": asset, "size": installer.len(), "sha256": sha256_hex(installer)})
        .to_string()
        .into_bytes();
    let signature = crate::tls::base64_encode(pair.sign(&manifest).as_ref());
    Ok((manifest, signature))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selfupdate::{parse_key, verify_manifest};
    use crate::tls::hex;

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
        assert!(
            sign_release(&private, "v1.0.0", "Bureau-Setup-1.0.0-/../x.exe", b"x").is_err(),
            "a folder in the name"
        );
    }

    #[test]
    fn the_name_must_fit_the_tag_when_signing_and_when_verifying() {
        let (private, public) = generate_key().unwrap();
        // Signing: another version's name, or one that isn't an installer, is refused.
        assert!(sign_release(&private, "v0.4.0", "Bureau-Setup-0.5.0.exe", b"x").is_err());
        assert!(sign_release(&private, "v0.4.0", "Bureau-Setup-0.4.0.exe", b"x").is_ok());
        // Verifying: a manifest signed by the right key but naming another version's installer.
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(&private).unwrap();
        let bytes = serde_json::json!({"v": 1, "tag": "v0.4.0", "asset": "Bureau-Setup-0.3.0.exe", "size": 1, "sha256": sha256_hex(b"x")})
            .to_string()
            .into_bytes();
        let sig = crate::tls::base64_encode(pair.sign(&bytes).as_ref());
        assert!(matches!(
            verify_manifest(&public, &bytes, &sig),
            Err(UpdateError::Refused(_))
        ));
    }
}
