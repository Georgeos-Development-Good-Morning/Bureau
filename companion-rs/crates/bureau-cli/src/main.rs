use clap::{Parser, Subcommand};

use bureau_cli::{
    claude_hook, computer_name, console, doctor, firmware, github_token, os_name, pair, self_update,
};
use bureau_core::board_info;
use bureau_core::companion_update::{CompanionUpdate, Facts, Installer};
use bureau_core::config;
use bureau_core::link::{self, BoardLink, LinkError, Who};
use bureau_core::paths::config_dir;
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
    // First, while the process has one thread: what the companion runs must not inherit its secrets (see `take_env_secrets`).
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

/// `claude-setup` and `omp-setup`, answered before config.toml is read: they need nothing of it, and
/// the uninstaller must be able to take the hooks out whatever state it is in.
fn agent_setup(cli: &Cli, dir: &std::path::Path) -> Option<std::process::ExitCode> {
    Some(match cli.command.as_ref()? {
        Command::ClaudeSetup {
            write,
            remove,
            settings,
        } => {
            let path = settings.as_deref().map_or_else(
                bureau_cli::claude_setup::settings_path,
                bureau_cli::omp_setup::expand_home,
            );
            let (hook_cmd, status_cmd) = bureau_cli::claude_setup::current_commands();
            let spool = bureau_core::claude::spool_dir(dir);
            exit_code(bureau_cli::claude_setup::run(
                &bureau_cli::claude_setup::Run {
                    write: *write,
                    undo: *remove,
                    path: &path,
                    spool: &spool,
                    omp: bureau_cli::omp_setup::is_installed(
                        &bureau_cli::omp_setup::extensions_dir(),
                    ),
                    now: board_info::unix_now(),
                    hook_cmd: &hook_cmd,
                    status_cmd: &status_cmd,
                    windows: cfg!(windows),
                },
                &mut console::Stdio,
            ))
        }
        Command::OmpSetup { write, remove } => {
            let exe = match std::env::current_exe() {
                Ok(exe) => exe,
                Err(e) => {
                    eprintln!("can't tell where this program is, so can't write its path: {e}");
                    return Some(std::process::ExitCode::FAILURE);
                }
            };
            exit_code(bureau_cli::omp_setup::run(
                *write,
                *remove,
                &bureau_cli::omp_setup::extensions_dir(),
                &bureau_core::claude::spool_dir(dir),
                bureau_cli::claude_setup::reports(&bureau_cli::claude_setup::settings_path()),
                &bureau_cli::claude_setup::hook_program(&exe),
                &mut console::Stdio,
            ))
        }
        _ => return None,
    })
}

async fn real_main() -> std::process::ExitCode {
    bureau_core::logging::init_logging();
    let cli = Cli::parse();
    let dir = config_dir();
    if let Some(code) = agent_setup(&cli, &dir) {
        return code;
    }
    let cfg = match config::load(&dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let host = cli.host.clone().unwrap_or(cfg.board.host.clone());
    let board = BoardLink::new(&dir, &cfg.board).at(cli.host.as_deref(), cli.port);
    match cli.command {
        Some(Command::Probe) => probe(&board).await,
        Some(Command::Doctor) => {
            for line in doctor::doctor(&dir, &cfg) {
                println!("{line}");
            }
            std::process::ExitCode::SUCCESS
        }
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
        }) => update_command(board, &file, force, !no_verify).await,
        Some(Command::Screenshot { out }) => debug_command(&board, Debug::Screenshot(out)).await,
        Some(Command::Perf { json }) => debug_command(&board, Debug::Perf(json)).await,
        Some(Command::ClaudeSetup { .. } | Command::OmpSetup { .. }) => {
            unreachable!("answered by agent_setup")
        }
        Some(Command::Init) => exit_code(bureau_cli::init::run(&dir, &mut console::Stdio)),
        Some(Command::TransitFind { place, radius }) => {
            let web = match bureau_runtime::web_http::HttpWeb::new(
                bureau_providers::web::Service::Transit,
            ) {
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
            let Some(get) = github_door() else {
                return std::process::ExitCode::FAILURE;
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
        None | Some(Command::Run) => run_command(&dir, cfg, board).await,
    }
}

/// `bureau run`: the Runtime until Ctrl-C. The reasons it ends that aren't Ctrl-C go to stderr.
async fn run_command(
    dir: &std::path::Path,
    cfg: config::Config,
    board: BoardLink,
) -> std::process::ExitCode {
    let cancel = bureau_runtime::Cancel::new();
    let on_ctrl_c = cancel.clone();
    tokio::spawn(async move {
        match tokio::signal::ctrl_c().await {
            Ok(()) => on_ctrl_c.cancel(),
            // It never fires then: no error is a reason to stop.
            Err(e) => tracing::debug!("can't listen for Ctrl-C: {e}"),
        }
    });
    let running = bureau_runtime::start_with(dir, cfg, board, cancel);
    match running.stopped().await {
        bureau_runtime::Stopped::Cancelled => std::process::ExitCode::SUCCESS,
        why => {
            eprintln!("{why}");
            std::process::ExitCode::FAILURE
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
async fn debug_command(board: &BoardLink, what: Debug) -> std::process::ExitCode {
    let http = match board.http().await {
        Ok(h) => h,
        Err(e) => {
            eprintln!("credentials: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let token = http.token().to_string();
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
    board: BoardLink,
    file: &std::path::Path,
    force: bool,
    verify: bool,
) -> std::process::ExitCode {
    // Read before anything else, so a computer that isn't paired hears so first.
    if let Err(e) = board.read_credentials().await {
        eprintln!("credentials: {e}");
        return std::process::ExitCode::FAILURE;
    }
    let computer = computer_name();
    let params = firmware::UpdateParams {
        link: board,
        file,
        force,
        verify,
        computer: &computer,
        version: env!("CARGO_PKG_VERSION"),
        poll: firmware::UpdateParams::POLL,
        limits: bureau_core::update_fate::Limits::default(),
        verify_every: firmware::UpdateParams::VERIFY_EVERY,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    exit_code(firmware::update(&params, &mut console::Stdio, &cancel).await)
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
    let Some(get) = github_door() else {
        return std::process::ExitCode::FAILURE;
    };
    let installer = Installer {
        exe: &exe,
        tmp: &tmp,
        key: key.as_ref(),
        launch: &selfupdate::spawn,
        elevated: bureau_core::private::is_elevated(),
    };
    let cx = self_update::Context {
        update: CompanionUpdate {
            get: &get,
            repo: &settings.repo,
            token: &token,
            dir,
            current: env!("CARGO_PKG_VERSION"),
        },
        facts: Facts::of(&installer),
        installer,
    };
    exit_code(self_update::run(&cx, check, &mut console::Stdio).await)
}

/// The door to GitHub's releases for `check-update` and `self-update`; None (the reason printed)
/// when it can't be made.
fn github_door() -> Option<bureau_core::web::Web> {
    bureau_runtime::github_http::GithubHttp::web()
        .map_err(|e| eprintln!("{e}"))
        .ok()
}

/// Closing politely, but never waiting more than 2 s for the board to answer.
async fn close(ws: &mut link::BoardSocket) {
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), ws.close(None)).await;
}

async fn probe(board: &BoardLink) -> std::process::ExitCode {
    let creds = match board.read_credentials().await {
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
    let (mut ws, creds) = match board.connect().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("TLS and WebSocket up: {}", board.url());
    // yield: true, so a running companion keeps the board (the answer is then `busy`, which
    // still proves the token: the board checks it first).
    let computer = computer_name();
    let who = Who {
        version: env!("CARGO_PKG_VERSION"),
        os: os_name(),
        computer: &computer,
    };
    let said = BoardLink::hello_once(&mut ws, &creds, &who).await;
    if !matches!(&said, Err(LinkError::Closed | LinkError::Broken(_))) {
        close(&mut ws).await;
    }
    match said {
        Ok(w) => println!(
            "signed in: board firmware {}",
            w.firmware.as_deref().unwrap_or("?")
        ),
        Err(LinkError::Busy { by, .. }) => println!(
            "token accepted; the board is in use by {}",
            if by.is_empty() {
                "another companion"
            } else {
                &by
            }
        ),
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The command each "bureau <command>" in `text` names, wherever the text tells someone to
    /// run one.
    fn named(text: &str) -> Vec<&str> {
        let runs = [
            "`bureau ",
            "`bureau-cli ",
            "run bureau-cli ",
            "run: bureau ",
            // How the texts say them: through `command::run` (Rust), `cli` (the window).
            "command::run(\"",
            "cli(\"",
        ];
        runs.iter()
            .flat_map(|run| text.split(run).skip(1))
            .map(|rest| {
                let end = rest.find(|c: char| !(c.is_ascii_lowercase() || c == '-'));
                &rest[..end.unwrap_or(rest.len())]
            })
            .filter(|word| !word.is_empty() && !word.starts_with('-'))
            .collect()
    }

    fn read_all(dir: &Path, out: &mut Vec<(std::path::PathBuf, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read_all(&path, out);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                out.push((path, text));
            }
        }
    }

    /// The crates whose texts a person reads.
    const SAYS: [&str; 4] = [
        "bureau-cli",
        "bureau-core",
        "bureau-providers",
        "bureau-runtime",
    ];

    /// A text names a command through `command::run`, which knows what the program is called on
    /// this computer (`bureau-cli` where it was installed): never by hand. Comments and tests may.
    #[test]
    fn no_text_writes_the_commands_name_by_hand() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for name in SAYS {
            read_all(&root.join("crates").join(name).join("src"), &mut files);
        }
        read_all(&root.join("app/src-tauri/src"), &mut files);
        let mut lines = 0;
        let mut by_hand = Vec::new();
        for (path, text) in &files {
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("tests.rs") {
                continue;
            }
            let text = text.replace("\r\n", "\n");
            let shipped = text.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
            for line in shipped.lines().map(str::trim) {
                lines += 1;
                // What marks omp's extension file as Bureau's is matched, not typed.
                let allowed = line.starts_with("//") || line.starts_with("const MARK:");
                if !allowed && (line.contains("`bureau ") || line.contains("`bureau-cli ")) {
                    by_hand.push(format!("{}: {line}", path.display()));
                }
            }
        }
        assert!(lines > 10_000, "{lines}: the sources were not found");
        assert!(by_hand.is_empty(), "{by_hand:#?}");
    }

    /// Every command a message, the settings window or the example config tells someone to run
    /// exists. (Comments are read too: they should name real commands as well.)
    #[test]
    fn every_command_the_texts_name_exists() {
        use clap::CommandFactory;
        let mut known: Vec<String> = Cli::command()
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        // What the installer runs (`bureau_cli::installer`), not in the help.
        known.extend(["stop-app", "shortcut"].map(String::from));
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for dir in SAYS {
            read_all(&root.join("crates").join(dir).join("src"), &mut files);
        }
        read_all(&root.join("app/src-tauri/src"), &mut files);
        read_all(&root.join("app/dist"), &mut files);
        let mut seen = 0;
        let mut wrong = Vec::new();
        for (path, text) in &files {
            for name in named(text) {
                seen += 1;
                if !known.iter().any(|k| k == name) {
                    wrong.push(format!("{}: bureau {name}", path.display()));
                }
            }
        }
        assert!(seen > 100, "{seen}: the texts were not found");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
