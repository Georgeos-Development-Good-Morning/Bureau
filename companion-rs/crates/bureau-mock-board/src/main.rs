//! `bureau-mock-board`: the fake board as a program.
//!
//! ```text
//! bureau-mock-board --token dev
//! BUREAU_TOKEN=dev bureau --host localhost --port 8765 run
//! ```
//!
//! The options are those of the Python `bureau-mock-board`, plus `--debug-pages` (the "Debug
//! pages" switch; off by default, as on the board).

use std::path::PathBuf;

use bureau_mock_board::board::Ending;
use bureau_mock_board::{Board, Options, OtaOptions, board, identity, serve};
use clap::Parser;
use tokio::net::TcpListener;

#[derive(Parser)]
#[command(about = "Fake Bureau board for testing")]
struct Args {
    /// Port to listen on (0: the system chooses; the line "mock board on ..." names it)
    #[arg(long, default_value_t = 8765)]
    port: u16,
    /// Address to listen on
    #[arg(long, default_value = "127.0.0.1", conflicts_with = "lan")]
    host: String,
    /// Listen on all IPv4 interfaces
    #[arg(long)]
    lan: bool,
    #[arg(long, default_value = "dev")]
    token: String,
    /// Send a fake media tap every N seconds
    #[arg(long, default_value_t = 0.0)]
    tap_every: f64,
    /// art_max in welcome (0: leave it out, like old firmware)
    #[arg(long, default_value_t = 352)]
    art_max: u32,
    /// The screen is dark at first, and lights up after N seconds
    #[arg(long, default_value_t = 0.0)]
    dark_for: f64,
    /// Send a sample `diag` after welcome
    #[arg(long)]
    diag: bool,
    /// The firmware version `welcome` names (an update changes it)
    #[arg(long, default_value = "mock")]
    firmware: String,
    /// Use this 6-digit pairing code (`bureau pair` needs --tls: it never pairs in plaintext)
    #[arg(long)]
    pair_code: Option<String>,
    /// Serve wss:// and https:// with a throwaway certificate like the board's
    #[arg(long)]
    tls: bool,
    /// With --tls: write the throwaway identity here (board.crt, board.keyfile) instead of a new
    /// temporary folder, so a test can pin board.crt
    #[arg(long, requires = "tls")]
    tls_dir: Option<PathBuf>,
    /// Switch the board's "Debug pages" on (/debug/screenshot, /debug/perf)
    #[arg(long)]
    debug_pages: bool,
    /// Also serve the update endpoints (and the rest of the HTTP side) on this port, as a second
    /// listener; they are always on the main port too, like the board's one HTTPS server
    #[arg(long, requires = "tls")]
    ota_port: Option<u16>,
    /// What is tapped on the 'Allow?' question
    #[arg(long, default_value = "allow", value_parser = ["allow", "deny", "timeout", "never"])]
    ota_answer: String,
    /// Status polls before the answer arrives
    #[arg(long, default_value_t = 0)]
    ota_answer_after: u32,
    /// The Confirm updates setting off: no question
    #[arg(long)]
    no_ota_confirm: bool,
    /// Firmware from before the question (404 to /update/request)
    #[arg(long)]
    ota_legacy: bool,
    /// What becomes of an installed image: kept after the trial, a crash that goes back to the old
    /// firmware, a board that never returns, or one without Wi-Fi that stays on trial
    #[arg(long, default_value = "kept", value_parser = ["kept", "crashes", "vanishes", "no-wifi"])]
    ota_ending: String,
    /// Seconds the board is away after an install (and after a crash)
    #[arg(long, default_value_t = 0.0)]
    ota_away: f64,
    /// Seconds the new firmware is on trial before it is kept (or crashes)
    #[arg(long, default_value_t = 0.0)]
    ota_trial: f64,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let host = if args.lan {
        "0.0.0.0".to_string()
    } else {
        args.host.clone()
    };
    let board = Board::new(Options {
        token: args.token,
        tap_every: args.tap_every,
        art_max: (args.art_max != 0).then_some(args.art_max),
        diag: args.diag.then(board::sample_diag),
        firmware: args.firmware,
        pair_code: args.pair_code,
        quiet: false,
        debug_pages: args.debug_pages,
        ota: OtaOptions {
            answer: args.ota_answer,
            answer_after: args.ota_answer_after,
            confirm: !args.no_ota_confirm,
            legacy: args.ota_legacy,
            ending: match args.ota_ending.as_str() {
                "crashes" => Ending::Crashes,
                "vanishes" => Ending::Vanishes,
                "no-wifi" => Ending::NoWifi,
                _ => Ending::Kept,
            },
            away_s: args.ota_away,
            trial_s: args.ota_trial,
            ..OtaOptions::default()
        },
    });
    if args.dark_for > 0.0 {
        board.set_screen(false);
        let (board, after) = (
            board.clone(),
            std::time::Duration::from_secs_f64(args.dark_for),
        );
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            board.set_screen(true);
        });
    }
    // Without `--tls-dir` the identity goes into a fresh private folder (not a name another
    // account on this computer could guess and plant), removed when the mock board ends.
    let mut scratch = None;
    let acceptor = args.tls.then(|| {
        let id = identity::make_identity("bureau");
        let folder = args.tls_dir.clone().unwrap_or_else(|| {
            let dir = tempfile::Builder::new()
                .prefix("bureau-mock-tls-")
                .tempdir()
                .unwrap_or_else(|e| {
                    eprintln!("can't make a private folder for the identity: {e}");
                    std::process::exit(2);
                });
            let path = dir.path().to_path_buf();
            scratch = Some(dir);
            path
        });
        if let Err(e) = id.write(&folder) {
            eprintln!("can't write the identity to {}: {e}", folder.display());
            std::process::exit(2);
        }
        println!("certificate fingerprint {}", id.fingerprint());
        id.acceptor()
    });
    let bind = |port: u16| {
        let host = host.clone();
        async move {
            TcpListener::bind((host.as_str(), port))
                .await
                .unwrap_or_else(|e| {
                    eprintln!("can't listen on {host}:{port}: {e}");
                    std::process::exit(2);
                })
        }
    };
    if let Some(port) = args.ota_port {
        let listener = bind(port).await;
        // the bound port: `--ota-port 0` lets the system choose
        let bound = listener.local_addr().map_or(port, |a| a.port());
        tokio::spawn(serve(board.clone(), listener, acceptor.clone()));
        println!("update endpoints on https://{host}:{bound}");
    }
    let listener = bind(args.port).await;
    let bound = listener.local_addr().map_or(args.port, |a| a.port());
    let scheme = if acceptor.is_some() { "wss" } else { "ws" };
    println!("mock board on {scheme}://{host}:{bound}/ws");
    tokio::select! {
        () = serve(board, listener, acceptor) => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    drop(scratch);
}
