//! The publisher's tool for the companion's signed releases (`release_signing.rs`, verified by
//! `selfupdate.rs`; the shipped programs don't carry the signing half). Run on the
//! publisher's own computer; the private key never goes in the repository or into CI logs.
//!
//!   cargo run -p bureau-core --example release_sign -- keygen [--force-insecure-path] <private-key-file>
//!       Writes a new Ed25519 private key (refuses to overwrite) and prints the public key as
//!       hex: build releases with BUREAU_RELEASE_PUBKEY=<that hex>.
//!
//!   cargo run -p bureau-core --example release_sign -- sign <private-key-file> <tag> <installer>
//!       Writes release-manifest.json and release-manifest.json.sig next to the installer;
//!       attach both to the GitHub release together with the installer.
//!
//!   cargo run -p bureau-core --example release_sign -- verify <public-key-hex> <tag> <installer>
//!       Checks the installer and the two files next to it the way an installed Bureau does.
//!
//! Releases are signed by `.github/workflows/release-app-draft.yml`; `sign` is the same by hand.
//!
//! The key file is created owner-only (mode 0600; on Windows a protected DACL with the current
//! user alone), and `keygen` reads that back and fails, deleting the file, if it isn't so. It
//! refuses a path inside a git work tree (one `git add .` from a commit) and, under WSL, a path on
//! a Windows drive (`/mnt/c/...`), where file modes are usually not enforced; the second only
//! with `--force-insecure-path`.
//!
//! Not done here, on purpose: the key is stored unencrypted (PKCS#8). Encrypting it with a
//! passphrase is out of scope; keep the file on an encrypted disk or removable media, offline,
//! and back it up the same way.

use std::path::Path;

use bureau_core::private;
use bureau_core::release_signing::{generate_key, sign_release};
use bureau_core::selfupdate::{MANIFEST_NAME, SIGNATURE_NAME, parse_key, verify_manifest};
use bureau_core::tls::{hex, sha256_hex};

/// Where a new key may be written: not in a git work tree, and not (without the flag) on a
/// drive whose permissions can't be trusted.
fn check_key_path(file: &str, force_insecure_path: bool) -> Result<(), String> {
    let path = Path::new(file);
    if private::inside_git_work_tree(path) {
        return Err(format!(
            "{file} is inside a git work tree: a private key there is one `git add` from a commit. Choose a folder outside every repository"
        ));
    }
    if private::is_wsl_drvfs_path(path) && !force_insecure_path {
        return Err(format!(
            "{file} is on a Windows drive seen from WSL (/mnt/...), which may ignore file permissions: the key could be readable by others. Use a path in the Linux filesystem, or pass --force-insecure-path to write it anyway"
        ));
    }
    Ok(())
}

fn keygen(file: &str, force_insecure_path: bool) -> Result<(), String> {
    check_key_path(file, force_insecure_path)?;
    let (private_key, public) = generate_key().map_err(|e| e.to_string())?;
    let mut f = private::create_private_file(Path::new(file)).map_err(|e| {
        format!("couldn't create {file}: {e} (an existing key is never overwritten)")
    })?;
    let written = std::io::Write::write_all(&mut f, &private_key).map_err(|e| e.to_string());
    drop(f);
    // Never trust the creation call alone: read the protection back.
    let owner_only = private::is_owner_only(Path::new(file));
    if written.is_err() || !matches!(owner_only, Ok(true)) {
        let _ = std::fs::remove_file(file);
        return Err(written.err().unwrap_or_else(|| {
            format!("{file} is not owner-only after creation (this file system doesn't keep the protection); the key was deleted")
        }));
    }
    println!("private key written to {file}: keep it secret and backed up, offline");
    println!("BUREAU_RELEASE_PUBKEY={}", hex(&public));
    Ok(())
}

/// The installer and the manifest beside it are release `tag`'s, signed with `public`.
fn verify(public: &str, tag: &str, installer: &str) -> Result<(), String> {
    let key = parse_key(public).ok_or("the public key is not 64 hex digits")?;
    let path = Path::new(installer);
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("can't read {}: {e}", p.display()));
    let data = read(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let signature = String::from_utf8(read(&dir.join(SIGNATURE_NAME))?)
        .map_err(|_| "the signature file is not text")?;
    let m = verify_manifest(&key, &read(&dir.join(MANIFEST_NAME))?, &signature)
        .map_err(|e| e.to_string())?;
    let name = path.file_name().and_then(|n| n.to_str());
    if m.tag != tag || Some(m.asset.as_str()) != name {
        return Err(format!(
            "the manifest is for {} {}, not {tag} {installer}",
            m.tag, m.asset
        ));
    }
    if m.size != data.len() as u64 || m.sha256 != sha256_hex(&data) {
        return Err("the installer is not the one the manifest names".into());
    }
    println!("{tag} {}: signed by this key, {} bytes", m.asset, m.size);
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["keygen", file] => keygen(file, false),
        ["keygen", "--force-insecure-path", file] | ["keygen", file, "--force-insecure-path"] => {
            keygen(file, true)
        }
        ["sign", key, tag, installer] => {
            let private = std::fs::read(key).map_err(|e| format!("can't read {key}: {e}"))?;
            let data =
                std::fs::read(installer).map_err(|e| format!("can't read {installer}: {e}"))?;
            let name = Path::new(installer)
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("bad installer path")?;
            let (manifest, signature) =
                sign_release(&private, tag, name, &data).map_err(|e| e.to_string())?;
            let dir = Path::new(installer).parent().unwrap_or(Path::new("."));
            std::fs::write(dir.join(MANIFEST_NAME), manifest).map_err(|e| e.to_string())?;
            std::fs::write(dir.join(SIGNATURE_NAME), signature).map_err(|e| e.to_string())?;
            println!(
                "wrote {MANIFEST_NAME} and {SIGNATURE_NAME} in {}",
                dir.display()
            );
            Ok(())
        }
        ["verify", public, tag, installer] => verify(public, tag, installer),
        _ => Err("usage: release_sign keygen [--force-insecure-path] <key-file> | release_sign sign <key-file> <tag> <installer> | release_sign verify <public-key-hex> <tag> <installer>".into()),
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
