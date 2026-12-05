use clap::{Parser, Subcommand};

use bureau_cli::{
    claude_hook, computer_name, console, doctor, firmware, github_http, github_token, os_name,
    pair, run, self_update,
};
use bureau_core::board_info;
use bureau_core::config::{self, BoardConfig};
use bureau_core::credentials;
use bureau_core::link;
use bureau_core::paths::config_dir;
use bureau_core::protocol::{Hello, Message, Reply, classify_reply, hello};
use bureau_core::{selfupdate, updates};

#[derive(Parser)]
#[command(name = "bureau", version, about = "Bureau desk display companion")]
struct Cli {
    /// The board's name or address (default: [board] host in config.toml)
    #[arg(long, global = true)]
    host: Option<String>,
    /// The board's encrypted port (default: [board] tls_port)
    #[arg(long, global = true)]
    port: Option<u16>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in once and report what the board answers (doesn't take the board from another companion)
    Probe,
    /// Create an example config.toml (never overwrites one)
    Init,
    /// List Transit stops near a place, with their ids (uses 2 API calls)
    TransitFind {
        /// latitude,longitude, e.g. 45.5017,-73.5673
        place: String,
        /// Metres around the place (at most 1500)
        #[arg(long, default_value_t = 400)]
        radius: u32,
    },
    /// Find Govee lights on this network (needs LAN Control on)
    GoveeScan {
        /// Name the lights found and add them to config.toml
        #[arg(long)]
        add: bool,
        /// Look over Bluetooth instead, for lights without LAN Control
        #[arg(long)]
        ble: bool,
    },
    /// Connect to the board and keep sending (the default)
    Run,
    /// Show what this computer supports
    Doctor,
    /// Pair this computer with the board (type the code it shows)
    Pair {
        /// What the board shows for this computer (default: this computer's name)
        #[arg(long)]
        name: Option<String>,
    },
    /// Send new firmware to the board over Wi-Fi (the board asks you first)
    Update {
        /// The firmware file (bureau.bin)
        file: std::path::PathBuf,
        /// Install even if the image is older than the board's firmware
        #[arg(long)]
        force: bool,
        /// Don't ask the board which firmware it runs after it restarts
        #[arg(long)]
        no_verify: bool,
    },
    /// Look for newer firmware on GitHub Releases (installs nothing)
    CheckUpdate {
        /// The board's firmware version (default: its last report to the companion)
        #[arg(long)]
        board_version: Option<String>,
    },
    /// The board's memory, uptime and Wi-Fi, from its last report
    BoardInfo,
    /// Save what the board's screen shows (needs Debug pages on, in its Settings)
    Screenshot {
        /// Where to save it (default bureau-screenshot-<time>.png)
        out: Option<std::path::PathBuf>,
    },
    /// The board's frame timing, touch, memory and stack numbers (needs Debug pages on)
    Perf {
        /// Print the board's JSON as it is
        #[arg(long)]
        json: bool,
    },
    /// Add Bureau's hooks and status line to Claude Code's settings.json
    ClaudeSetup {
        /// Change settings.json (a backup is made)
        #[arg(long)]
        write: bool,
        /// Take Bureau's hooks out again
        #[arg(long)]
        remove: bool,
        /// The settings.json to edit (default: ~/.claude/settings.json)
        #[arg(long)]
        settings: Option<String>,
    },
    /// Show omp agent sessions on the board's Claude Code page
    OmpSetup {
        /// Write the omp extension
        #[arg(long)]
        write: bool,
        /// Delete it again
        #[arg(long)]
        remove: bool,
    },
    /// Check GitHub Releases for a newer installer (asks before installing)
    SelfUpdate {
        /// Only say whether there is one
        #[arg(long)]
        check: bool,
    },
    /// What Claude Code runs on every prompt and tool call (reads stdin, prints nothing)
    ClaudeHook,
    /// What Claude Code runs to draw its status line (records usage, prints a line)
    ClaudeStatusline {
        /// Run your previous status-line command and print its output instead
        #[arg(long)]
        then: Option<String>,
    },
}

/// The Claude Code hooks are handled before anything else starts (no logging, no config, no
/// runtime): they must be fast and silent, and exit 0 whatever happens. The command is the first
/// argument that isn't a global option, so `bureau --host x claude-hook` works too.
fn claude_command(args: &[std::ffi::OsString]) -> Option<std::process::ExitCode> {
    let mut rest = args.iter().skip(1).peekable();
    while let Some(arg) = rest.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--host" | "--port" => {
                rest.next();
            }
            t if t.starts_with("--host=") || t.starts_with("--port=") => {}
            "claude-hook" => return Some(claude_hook::hook_main()),
            "claude-statusline" => {
                let args: Vec<String> = rest.map(|a| a.to_string_lossy().into_owned()).collect();
                return Some(claude_hook::statusline_main(&args));
            }
            _ => return None,
        }
    }
    None
}

fn main() -> std::process::ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(code) = claude_command(&args) {
        return code;
    }
    // First, while the process has one thread: what the companion (or the Inno uninstaller the
    // installer helper starts) runs must not inherit its secrets (see `take_env_secrets`).
    bureau_core::secrets::take_env_secrets();
    // The installer's helpers: no config, no logging, no runtime.
    if let Some(code) = bureau_cli::installer::dispatch(&args) {
        return code;
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(real_main()),
        Err(e) => {
            eprintln!("couldn't start the runtime: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn real_main() -> std::process::ExitCode {
    bureau_core::logging::init_logging();
    let cli = Cli::parse();
    let dir = config_dir();
    let cfg = match config::load(&dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let host = cli.host.clone().unwrap_or(cfg.board.host.clone());
    let port = cli.port.unwrap_or(cfg.board.tls_port);
    match cli.command {
        Some(Command::Probe) => probe(&dir, &host, port).await,
        Some(Command::Doctor) => doctor::doctor(&dir, &cfg),
        Some(Command::BoardInfo) => {
            let (text, ok) =
                board_info::report(&board_info::diag_path(&dir), board_info::unix_now());
            println!("{text}");
            exit_code(i32::from(!ok))
        }
        Some(Command::Pair { name }) => {
            pair_command(
                &dir,
                &cfg,
                &host,
                name.as_deref(),
                cli.host.is_some(),
                cli.port,
            )
            .await
        }
        Some(Command::Update {
            file,
            force,
            no_verify,
        }) => update_command(&dir, &host, port, &file, force, !no_verify).await,
        Some(Command::Screenshot { out }) => {
            debug_command(&dir, &host, port, Debug::Screenshot(out)).await
        }
        Some(Command::Perf { json }) => debug_command(&dir, &host, port, Debug::Perf(json)).await,
        Some(Command::ClaudeSetup {
            write,
            remove,
            settings,
        }) => {
            let path = settings.as_deref().map_or_else(
                bureau_cli::claude_setup::settings_path,
                bureau_cli::omp_setup::expand_home,
            );
            let (hook_cmd, status_cmd) = bureau_cli::claude_setup::current_commands();
            let spool = bureau_core::claude::spool_dir(&dir);
            exit_code(bureau_cli::claude_setup::run(
                &bureau_cli::claude_setup::Run {
                    write,
                    undo: remove,
                    path: &path,
                    spool: &spool,
                    now: board_info::unix_now(),
                    hook_cmd: &hook_cmd,
                    status_cmd: &status_cmd,
                    windows: cfg!(windows),
                },
                &mut console::Stdio,
            ))
        }
        Some(Command::OmpSetup { write, remove }) => {
            let exe = match std::env::current_exe() {
                Ok(exe) => exe,
                Err(e) => {
                    eprintln!("can't tell where this program is, so can't write its path: {e}");
                    return std::process::ExitCode::FAILURE;
                }
            };
            exit_code(bureau_cli::omp_setup::run(
                write,
                remove,
                &bureau_cli::omp_setup::extensions_dir(),
                &bureau_core::claude::spool_dir(&dir),
                &bureau_cli::claude_setup::hook_program(&exe),
                &mut console::Stdio,
            ))
        }
        Some(Command::Init) => exit_code(bureau_cli::init::run(&dir, &mut console::Stdio)),
        Some(Command::TransitFind { place, radius }) => {
            let web =
                match bureau_cli::web_http::HttpWeb::new(bureau_providers::web::Service::Transit) {
                    Ok(w) => w,
                    Err(e) => {
                        eprintln!("{e}");
                        return std::process::ExitCode::FAILURE;
                    }
                };
            let key = bureau_core::secrets::system()
                .value(&bureau_core::secrets::TRANSIT)
                .expose()
                .to_string();
            exit_code(bureau_cli::transit_find::run(
                &place,
                radius,
                &key,
                &dir,
                std::sync::Arc::new(web),
                std::sync::Arc::new(bureau_providers::web::SystemClock::new()),
                &mut console::Stdio,
            ))
        }
        Some(Command::GoveeScan { add, ble }) => {
            if ble {
                return exit_code(bureau_cli::govee_setup::run_ble(
                    add,
                    &dir.join(config::CONFIG_FILE),
                    &bureau_cli::govee_setup::ble_scan,
                    &mut console::Stdio,
                ));
            }
            exit_code(bureau_cli::govee_setup::run(
                add,
                &dir.join(config::CONFIG_FILE),
                &bureau_cli::govee_setup::lan_scan,
                &mut console::Stdio,
            ))
        }
        Some(Command::CheckUpdate { board_version }) => {
            let get: bureau_core::web::Web = match github_http::GithubHttp::new() {
                Ok(g) => std::sync::Arc::new(g),
                Err(e) => {
                    eprintln!("{e}");
                    return std::process::ExitCode::FAILURE;
                }
            };
            let code = firmware::check_update(
                &dir,
                &cfg,
                &get,
                &github_token(),
                board_version.as_deref(),
                &mut console::Stdio,
            )
            .await;
            exit_code(code)
        }
        Some(Command::SelfUpdate { check }) => self_update_command(&dir, &cfg, check).await,
        // Normally handled in `main` before anything starts; here for completeness.
        Some(Command::ClaudeHook) => claude_hook::hook_main(),
        Some(Command::ClaudeStatusline { then }) => {
            let args: Vec<String> = then
                .into_iter()
                .flat_map(|t| ["--then".to_string(), t])
                .collect();
            claude_hook::statusline_main(&args)
        }
        None | Some(Command::Run) => {
            let board = BoardConfig {
                host,
                tls_port: port,
                ..cfg.board.clone()
            };
            run::run(&dir, &board, &cfg).await
        }
    }
}

fn exit_code(code: i32) -> std::process::ExitCode {
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}

async fn pair_command(
    dir: &std::path::Path,
    cfg: &config::Config,
    host: &str,
    name: Option<&str>,
    host_given: bool,
    port_given: Option<u16>,
) -> std::process::ExitCode {
    let Some(keyring) = bureau_core::system_keyring() else {
        eprintln!(
            "this build has no OS keychain on this platform yet: pairing can't save the token here"
        );
        return std::process::ExitCode::FAILURE;
    };
    let computer = computer_name();
    let options = pair::Options {
        host: host_given.then_some(host),
        port: port_given,
        name,
        cfg_host: &cfg.board.host,
        cfg_tls_port: cfg.board.tls_port,
        version: env!("CARGO_PKG_VERSION"),
        os: os_name(),
        computer: &computer,
    };
    let find = || -> futures_util::future::BoxFuture<'static, Vec<bureau_core::mdns::Found>> {
        Box::pin(bureau_core::mdns::discover(std::time::Duration::from_secs(
            2,
        )))
    };
    exit_code(pair::run(&options, dir, &keyring, &mut console::Stdio, &find).await)
}

enum Debug {
    Screenshot(Option<std::path::PathBuf>),
    Perf(bool),
}

/// Signs in with the saved credentials and runs one of the board's debug-page commands.
async fn debug_command(
    dir: &std::path::Path,
    host: &str,
    port: u16,
    what: Debug,
) -> std::process::ExitCode {
    let creds = match credentials::load(dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("credentials: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let token = creds.token.expose().to_string();
    let http = bureau_core::boardhttp::BoardHttp::new(host, port, creds);
    let con = &mut console::Stdio;
    exit_code(match what {
        Debug::Screenshot(out) => {
            let now = board_info::unix_now();
            bureau_cli::debug::screenshot(&http, &token, out.as_deref(), now, con).await
        }
        Debug::Perf(json) => bureau_cli::debug::perf(&http, &token, json, con).await,
    })
}

async fn update_command(
    dir: &std::path::Path,
    host: &str,
    port: u16,
    file: &std::path::Path,
    force: bool,
    verify: bool,
) -> std::process::ExitCode {
    let creds = match credentials::load(dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("credentials: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let computer = computer_name();
    let params = firmware::UpdateParams {
        host,
        port,
        file,
        force,
        verify,
        computer: &computer,
        version: env!("CARGO_PKG_VERSION"),
        poll: firmware::UpdateParams::POLL,
        verify_within: firmware::UpdateParams::VERIFY_WITHIN,
        verify_every: firmware::UpdateParams::VERIFY_EVERY,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    exit_code(firmware::update(&params, &creds, &mut console::Stdio, &cancel).await)
}

async fn self_update_command(
    dir: &std::path::Path,
    cfg: &config::Config,
    check: bool,
) -> std::process::ExitCode {
    let settings = updates::Settings::from_config(cfg);
    let exe = std::env::current_exe().unwrap_or_default();
    // Never the shared temporary folder: the installer is staged in this user's own data folder.
    let tmp = bureau_core::private::updates_dir();
    let (token, key) = (github_token(), selfupdate::publisher_key());
    let cx = self_update::Context {
        dir,
        repo: &settings.repo,
        token: &token,
        current: env!("CARGO_PKG_VERSION"),
        exe: &exe,
        tmp: &tmp,
        key: key.as_ref(),
    };
    let get: bureau_core::web::Web = match github_http::GithubHttp::new() {
        Ok(g) => std::sync::Arc::new(g),
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    exit_code(self_update::run(&cx, check, &get, &selfupdate::spawn, &mut console::Stdio).await)
}

const HELLO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Closing politely, but never waiting more than 2 s for the board to answer.
async fn close(ws: &mut link::BoardSocket) {
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), ws.close(None)).await;
}

async fn probe(dir: &std::path::Path, host: &str, port: u16) -> std::process::ExitCode {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as Ws;

    let creds = match credentials::load(dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("credentials: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!(
        "pinned certificate {}",
        bureau_core::tls::fingerprint(&creds.pin)
    );
    let mut ws = match link::connect(host, port, &creds).await {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("TLS and WebSocket up: {}", link::url(host, port));
    // yield: true, so a running Python companion keeps the board (the answer is then `busy`,
    // which still proves the token: the board checks it first).
    let h = hello(&Hello {
        token: creds.token.expose(),
        version: env!("CARGO_PKG_VERSION"),
        os: os_name(),
        computer: &computer_name(),
        capabilities: &[],
        yield_: true,
    });
    if ws.send(Ws::text(h.encode())).await.is_err() {
        eprintln!("the board closed the connection");
        return std::process::ExitCode::FAILURE;
    }
    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    let text = loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
            Ok(Some(Ok(Ws::Text(t)))) => break t.to_string(),
            Ok(Some(Ok(Ws::Binary(_)))) => {
                eprintln!("protocol error: the board answered hello with a binary frame");
                close(&mut ws).await;
                return std::process::ExitCode::FAILURE;
            }
            Ok(Some(Ok(_))) | Ok(None) => {
                eprintln!("the board closed the connection");
                return std::process::ExitCode::FAILURE;
            }
            Ok(Some(Err(e))) => {
                eprintln!("the connection broke: {e}");
                return std::process::ExitCode::FAILURE;
            }
            Err(_) => {
                eprintln!("no answer to hello within 5 s");
                close(&mut ws).await;
                return std::process::ExitCode::FAILURE;
            }
        }
    };
    close(&mut ws).await;
    match Message::decode(&text).map(|m| classify_reply(&m, &[creds.token.expose()])) {
        Ok(Reply::Welcome(w)) => println!(
            "signed in: board firmware {}",
            w.firmware.as_deref().unwrap_or("?")
        ),
        Ok(Reply::Busy { by, .. }) => println!(
            "token accepted; the board is in use by {}",
            if by.is_empty() {
                "another companion"
            } else {
                &by
            }
        ),
        Ok(Reply::Refused { code }) => {
            eprintln!("refused: {code}");
            return std::process::ExitCode::FAILURE;
        }
        Ok(Reply::Unexpected(t)) => {
            eprintln!("expected welcome, got {t}");
            return std::process::ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("bad answer: {e}");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}
