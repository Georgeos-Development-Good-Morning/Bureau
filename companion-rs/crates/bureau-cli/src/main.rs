use clap::{Parser, Subcommand};

use bureau_core::config;
use bureau_core::credentials;
use bureau_core::link;
use bureau_core::paths::config_dir;
use bureau_core::protocol::{Hello, Message, Reply, classify_reply, hello};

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
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "computer".into())
        .split('.')
        .next()
        .unwrap_or("computer")
        .to_string()
}

fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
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
        None => {
            eprintln!("nothing to do yet: try `bureau probe`");
            std::process::ExitCode::FAILURE
        }
    }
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
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await;
    let _ = ws.close(None).await;
    let text = match reply {
        Ok(Some(Ok(frame))) if frame.is_text() => {
            frame.into_text().map(|t| t.to_string()).unwrap_or_default()
        }
        _ => {
            eprintln!("no answer to hello within 5 s");
            return std::process::ExitCode::FAILURE;
        }
    };
    match Message::decode(&text).map(|m| classify_reply(&m)) {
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
