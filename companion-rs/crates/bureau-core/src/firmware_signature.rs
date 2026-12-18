//! The signature on a board firmware image: what an image downloaded from GitHub must pass before
//! it goes anywhere near a board (docs/SECURITY.md, "Signed firmware updates").
//!
//! Nothing calls it today: the companion downloads no firmware. It is kept for the firmware offer;
//! the download that used it (`updates::download_image`) was last in commit 988a5e3.
//!
//! The format is ESP-IDF's Secure Boot V2 RSA one, as `espsecure sign_data --version 2` writes it
//! and `esp_ota_end()` reads it on a board running the signed-update profile
//! (`components/esp_rom/esp32s3/include/esp32s3/rom/secure_boot.h`, `ets_secure_boot_sig_block_t`):
//! the image, padded with 0xFF to a whole number of 4 KB sectors, then one 4 KB signature sector
//! whose first 1216 bytes are the block:
//!
//! | bytes      | field                                                              |
//! |------------|--------------------------------------------------------------------|
//! | 0          | magic 0xE7                                                         |
//! | 1          | version 0x02 (RSA-3072, RSA-PSS)                                   |
//! | 2..4       | reserved                                                           |
//! | 4..36      | SHA-256 of everything before the signature sector                  |
//! | 36..420    | the public key's modulus n, little-endian                          |
//! | 420..424   | its exponent e, little-endian u32                                  |
//! | 424..812   | rinv and m' (for the chip's RSA hardware; not needed here)         |
//! | 812..1196  | the RSA-PSS signature (SHA-256, MGF1-SHA-256, 32-byte salt), LE    |
//! | 1196..1200 | CRC-32 (zlib's) of bytes 0..1196, little-endian                    |
//! | 1200..1216 | padding                                                            |
//!
//! The signature is over the SHA-256 of the padded image (signed "prehashed", so it verifies as
//! an RSA-PSS signature of the padded image itself). The key in the block proves nothing by
//! itself: anyone can sign with their own key. What makes it Bureau's is that the SHA-256 of
//! that key's DER SubjectPublicKeyInfo equals the digest pinned at build time
//! ([`PINNED_KEY_SHA256`], from the same `BUREAU_SIGNING_PUBKEY_SHA256` the release workflows
//! check the signing key against before they sign).
//!
//! Only block 0 is read: the release workflows sign with one key.

use crate::tls::hex;

/// The SHA-256 (hex) of the DER SubjectPublicKeyInfo of the key release images are signed
/// with, compiled in from `BUREAU_SIGNING_PUBKEY_SHA256` at build time; None in a build without it.
pub const PINNED_KEY_SHA256: Option<&str> = option_env!("BUREAU_SIGNING_PUBKEY_SHA256");

pub const SECTOR: usize = 4096;
pub const BLOCK_LEN: usize = 1216;
const MAGIC: u8 = 0xE7;
const VERSION_RSA: u8 = 0x02;
const DIGEST: std::ops::Range<usize> = 4..36;
const MODULUS: std::ops::Range<usize> = 36..420;
const EXPONENT: std::ops::Range<usize> = 420..424;
const SIGNATURE: std::ops::Range<usize> = 812..1196;
const CRC_AT: usize = 1196;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error(
        "this companion was built without the firmware signing key's digest (BUREAU_SIGNING_PUBKEY_SHA256), so it can't check who signed a downloaded image"
    )]
    NoPin,
    #[error("the firmware signing key's digest compiled into this companion isn't 64 hex digits")]
    BadPin,
    #[error(
        "the image isn't a whole number of 4 KB sectors, so it can't end with a signature (cut short?)"
    )]
    NotSectors,
    #[error("the image carries no signature")]
    Unsigned,
    #[error("the image's signature block is not an RSA-3072 one (version {0})")]
    NotRsa(u8),
    #[error("the image's signature block is damaged (its CRC doesn't match)")]
    BadCrc,
    #[error("the image was changed after it was signed (its digest doesn't match)")]
    DigestMismatch,
    #[error("the image is signed with another key (SHA-256 {found}), not Bureau's release key")]
    WrongKey { found: String },
    #[error("the image's signature doesn't verify with the key it names")]
    BadSignature,
    #[error("the image's signature sector holds more than one signature block")]
    TrailingData,
}

/// What a valid signature says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// SHA-256 (hex) of the signing key's DER SubjectPublicKeyInfo.
    pub key_sha256: String,
}

/// The pinned digest as bytes, or why there is none.
pub fn pinned_key() -> Result<[u8; 32], SignatureError> {
    parse_pin(PINNED_KEY_SHA256)
}

/// A 64-hex-digit digest (any case, surrounding spaces ignored); `None` or empty is "no pin".
pub fn parse_pin(text: Option<&str>) -> Result<[u8; 32], SignatureError> {
    let text = text.map(str::trim).unwrap_or_default();
    if text.is_empty() {
        return Err(SignatureError::NoPin);
    }
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SignatureError::BadPin);
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| SignatureError::BadPin)?;
    }
    Ok(out)
}

/// Checks `image`'s signature block against the key pinned as `pin` (the SHA-256 of its DER
/// SubjectPublicKeyInfo). Cheap checks first; the RSA one last.
pub fn verify(image: &[u8], pin: &[u8; 32]) -> Result<Verified, SignatureError> {
    if image.len() < 2 * SECTOR || !image.len().is_multiple_of(SECTOR) {
        // One sector or less can't hold an image and its signature sector, whatever its size.
        return Err(if image.len() <= SECTOR {
            SignatureError::Unsigned
        } else {
            SignatureError::NotSectors
        });
    }
    let (contents, sector) = image.split_at(image.len() - SECTOR);
    let block = &sector[..BLOCK_LEN];
    if block[0] != MAGIC {
        return Err(SignatureError::Unsigned);
    }
    if block[1] != VERSION_RSA {
        return Err(SignatureError::NotRsa(block[1]));
    }
    // The rest of the sector is erased flash (0xFF), as espsecure leaves it: nothing there is
    // signed, so nothing may be (one key per release; a second block is refused too).
    if sector[BLOCK_LEN..].iter().any(|&b| b != 0xFF) {
        return Err(SignatureError::TrailingData);
    }
    let stored_crc = u32::from_le_bytes(block[CRC_AT..CRC_AT + 4].try_into().expect("4 bytes"));
    if crc32(&block[..CRC_AT]) != stored_crc {
        return Err(SignatureError::BadCrc);
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, contents);
    if digest.as_ref() != &block[DIGEST] {
        return Err(SignatureError::DigestMismatch);
    }
    let n: Vec<u8> = block[MODULUS].iter().rev().copied().collect();
    let e = u32::from_le_bytes(block[EXPONENT].try_into().expect("4 bytes"));
    let key = spki_sha256(&n, e);
    if &key != pin {
        return Err(SignatureError::WrongKey { found: hex(&key) });
    }
    let signature: Vec<u8> = block[SIGNATURE].iter().rev().copied().collect();
    // ring refuses an exponent written with leading zero bytes.
    let e_bytes = e.to_be_bytes();
    let first = e_bytes.iter().position(|b| *b != 0).unwrap_or(3);
    let components = ring::signature::RsaPublicKeyComponents {
        n: &n[..],
        e: &e_bytes[first..],
    };
    components
        .verify(
            &ring::signature::RSA_PSS_2048_8192_SHA256,
            contents,
            &signature,
        )
        .map_err(|_| SignatureError::BadSignature)?;
    Ok(Verified {
        key_sha256: hex(&key),
    })
}

/// SHA-256 of the DER SubjectPublicKeyInfo of the RSA key (n big-endian, e): the digest
/// `openssl pkey -pubin -outform DER | openssl dgst -sha256` gives for the same key.
pub fn spki_sha256(n: &[u8], e: u32) -> [u8; 32] {
    // AlgorithmIdentifier { rsaEncryption, NULL }
    const ALGORITHM: [u8; 15] = [
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let mut key = der_uint(n);
    key.extend(der_uint(&e.to_be_bytes()));
    let mut bits = vec![0u8]; // no unused bits
    bits.extend(der(0x30, &key));
    let mut body = ALGORITHM.to_vec();
    body.extend(der(0x03, &bits));
    let spki = der(0x30, &body);
    let mut out = [0u8; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, &spki).as_ref());
    out
}

fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = body.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend_from_slice(body);
    out
}

/// A non-negative INTEGER: no leading zeros, one 0x00 when the top bit is set.
fn der_uint(be: &[u8]) -> Vec<u8> {
    let start = be.iter().position(|b| *b != 0).unwrap_or(be.len());
    let mut body = Vec::with_capacity(be.len() - start + 1);
    if start == be.len() || be[start] & 0x80 != 0 {
        body.push(0);
    }
    body.extend_from_slice(&be[start..]);
    der(0x02, &body)
}

/// zlib's CRC-32 (reflected, polynomial 0xEDB88320), as `espsecure` computes the block's CRC and
/// `esp_rom_crc32_le(0, …)` checks it. 1196 bytes: a table isn't worth it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made by ESP-IDF 6.1.1's espsecure with two throwaway keys (tests/fixtures/firmware_signature).
    const SIGNED_A: &[u8] =
        include_bytes!("../tests/fixtures/firmware_signature/test-key-a-signed.bin");
    const SIGNED_B: &[u8] =
        include_bytes!("../tests/fixtures/firmware_signature/test-key-b-signed.bin");
    const KEY_A: &str = "e7b15803f05c3e4833c70023fc55429bb8205ac52ddb491d21e6ad242bf730ab";
    const KEY_B: &str = "e582e402230b7eaa37812923e9fdca710fc3b4258a7e18d5283c965c407d23ae";

    fn pin(text: &str) -> [u8; 32] {
        parse_pin(Some(text)).unwrap()
    }

    fn block_start(image: &[u8]) -> usize {
        image.len() - SECTOR
    }

    /// Rewrites the block's CRC so a test reaches the check after it.
    fn fix_crc(image: &mut [u8]) {
        let b = block_start(image);
        let crc = crc32(&image[b..b + CRC_AT]);
        image[b + CRC_AT..b + CRC_AT + 4].copy_from_slice(&crc.to_le_bytes());
    }

    #[test]
    fn the_crc_is_zlibs() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn what_espsecure_signs_verifies_against_its_pin() {
        assert_eq!(
            verify(SIGNED_A, &pin(KEY_A)),
            Ok(Verified {
                key_sha256: KEY_A.into()
            })
        );
        assert_eq!(
            verify(SIGNED_B, &pin(KEY_B)).map(|v| v.key_sha256),
            Ok(KEY_B.into())
        );
    }

    #[test]
    fn each_way_an_image_is_refused() {
        type Change = fn(&mut Vec<u8>);
        let cases: &[(&str, Change, &str, SignatureError)] = &[
            (
                "tampered image byte",
                |im| im[100] ^= 1,
                KEY_A,
                SignatureError::DigestMismatch,
            ),
            (
                "tampered image byte, digest rewritten to match",
                |im| {
                    im[100] ^= 1;
                    let b = block_start(im);
                    let d = ring::digest::digest(&ring::digest::SHA256, &im[..b]);
                    im[b + 4..b + 36].copy_from_slice(d.as_ref());
                    fix_crc(im);
                },
                KEY_A,
                SignatureError::BadSignature,
            ),
            (
                "bytes after the signature block",
                |im| {
                    let b = block_start(im);
                    im[b + BLOCK_LEN + 100] = 0;
                },
                KEY_A,
                SignatureError::TrailingData,
            ),
            (
                "tampered signature, CRC rewritten",
                |im| {
                    let b = block_start(im);
                    im[b + 900] ^= 0x10;
                    fix_crc(im);
                },
                KEY_A,
                SignatureError::BadSignature,
            ),
            (
                "tampered signature, CRC left",
                |im| {
                    let b = block_start(im);
                    im[b + 900] ^= 0x10;
                },
                KEY_A,
                SignatureError::BadCrc,
            ),
            (
                "bad CRC",
                |im| {
                    let b = block_start(im);
                    im[b + CRC_AT] ^= 0xFF;
                },
                KEY_A,
                SignatureError::BadCrc,
            ),
            (
                "missing block (signature sector cut off)",
                |im| im.truncate(im.len() - SECTOR),
                KEY_A,
                SignatureError::Unsigned,
            ),
            (
                "missing block (sector blank)",
                |im| {
                    let b = block_start(im);
                    im[b..].fill(0xFF);
                },
                KEY_A,
                SignatureError::Unsigned,
            ),
            (
                "truncated block",
                |im| im.truncate(im.len() - 2000),
                KEY_A,
                SignatureError::NotSectors,
            ),
            (
                "trailing byte",
                |im| im.push(0),
                KEY_A,
                SignatureError::NotSectors,
            ),
            (
                "not RSA",
                |im| {
                    let b = block_start(im);
                    im[b + 1] = 0x03;
                    fix_crc(im);
                },
                KEY_A,
                SignatureError::NotRsa(3),
            ),
            (
                "key swapped for another, CRC rewritten",
                |im| {
                    let b = block_start(im);
                    let other = &SIGNED_B[block_start(SIGNED_B)..];
                    im[b + 36..b + 812].copy_from_slice(&other[36..812]);
                    fix_crc(im);
                },
                KEY_B,
                SignatureError::BadSignature,
            ),
            ("empty", |im| im.clear(), KEY_A, SignatureError::Unsigned),
        ];
        for (name, change, key, want) in cases {
            let mut im = SIGNED_A.to_vec();
            change(&mut im);
            assert_eq!(verify(&im, &pin(key)).as_ref(), Err(want), "{name}");
        }
        // Wrong key: a valid image signed by someone else.
        assert_eq!(
            verify(SIGNED_B, &pin(KEY_A)),
            Err(SignatureError::WrongKey {
                found: KEY_B.into()
            })
        );
        assert_eq!(
            verify(SIGNED_A, &pin(KEY_B)),
            Err(SignatureError::WrongKey {
                found: KEY_A.into()
            })
        );
    }

    #[test]
    fn the_pin_is_64_hex_digits_or_nothing() {
        assert_eq!(parse_pin(None), Err(SignatureError::NoPin));
        assert_eq!(parse_pin(Some("  ")), Err(SignatureError::NoPin));
        assert_eq!(parse_pin(Some("abc")), Err(SignatureError::BadPin));
        assert_eq!(
            parse_pin(Some(&"g".repeat(64))),
            Err(SignatureError::BadPin)
        );
        assert_eq!(
            parse_pin(Some(&format!(" {} ", KEY_A.to_uppercase()))),
            Ok(pin(KEY_A))
        );
    }

    #[test]
    fn the_key_digest_is_the_spki_one() {
        // The modulus and exponent as the block carries them hash to the SPKI digest Python's
        // `cryptography` gave for the same key (README in the fixtures folder).
        let b = block_start(SIGNED_A);
        let n: Vec<u8> = SIGNED_A[b + 36..b + 420].iter().rev().copied().collect();
        assert_eq!(hex(&spki_sha256(&n, 65537)), KEY_A);
        assert_eq!(der_uint(&[0, 0, 1]), vec![2, 1, 1]);
        assert_eq!(der_uint(&[0x80]), vec![2, 2, 0, 0x80]);
        assert_eq!(der_uint(&[0]), vec![2, 1, 0]);
        assert_eq!(&der(0x30, &[0; 300])[..4], &[0x30, 0x82, 0x01, 0x2c]);
    }
}
