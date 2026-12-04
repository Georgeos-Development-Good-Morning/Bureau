//! The publisher's tool for the companion's signed releases (selfupdate.rs). Run on the
//! publisher's own computer; the private key never goes in the repository or into CI logs.
//!
//!   cargo run -p bureau-core --example release_sign -- keygen <private-key-file>
//!       Writes a new Ed25519 private key (refuses to overwrite) and prints the public key as
//!       hex: build releases with BUREAU_RELEASE_PUBKEY=<that hex>.
//!
//!   cargo run -p bureau-core --example release_sign -- sign <private-key-file> <tag> <installer>
//!       Writes release-manifest.json and release-manifest.json.sig next to the installer;
//!       attach both to the GitHub release together with the installer.

use std::path::Path;

use bureau_core::selfupdate::{MANIFEST_NAME, SIGNATURE_NAME, generate_key, sign_release};
use bureau_core::tls::hex;

fn run(args: &[String]) -> Result<(), String> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", file] => {
            let (private, public) = generate_key().map_err(|e| e.to_string())?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut f = options
                .open(file)
                .map_err(|e| format!("couldn't create {file}: {e} (an existing key is never overwritten)"))?;
            std::io::Write::write_all(&mut f, &private).map_err(|e| e.to_string())?;
            println!("private key written to {file}: keep it secret and backed up, offline");
            println!("BUREAU_RELEASE_PUBKEY={}", hex(&public));
            Ok(())
        }
        ["sign", key, tag, installer] => {
            let private = std::fs::read(key).map_err(|e| format!("can't read {key}: {e}"))?;
            let data = std::fs::read(installer).map_err(|e| format!("can't read {installer}: {e}"))?;
            let name = Path::new(installer).file_name().and_then(|n| n.to_str()).ok_or("bad installer path")?;
            let (manifest, signature) = sign_release(&private, tag, name, &data).map_err(|e| e.to_string())?;
            let dir = Path::new(installer).parent().unwrap_or(Path::new("."));
            std::fs::write(dir.join(MANIFEST_NAME), manifest).map_err(|e| e.to_string())?;
            std::fs::write(dir.join(SIGNATURE_NAME), signature).map_err(|e| e.to_string())?;
            println!("wrote {MANIFEST_NAME} and {SIGNATURE_NAME} in {}", dir.display());
            Ok(())
        }
        _ => Err("usage: release_sign keygen <key-file> | release_sign sign <key-file> <tag> <installer>".into()),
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
