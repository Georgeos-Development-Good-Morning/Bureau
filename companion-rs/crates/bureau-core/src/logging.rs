//! Log setup shared by the CLI and the later tray app.
//!
//! `RUST_LOG=trace` must never print the token: tungstenite's frame traces include the `hello`
//! frame. So these targets are capped at `info` whatever `RUST_LOG` says.

use tracing_subscriber::EnvFilter;

/// Targets whose trace output can carry frame contents (the token travels in `hello`).
pub const CAPPED_TARGETS: &[&str] = &["tungstenite", "tokio_tungstenite"];

/// The filter for `env` (the value of `RUST_LOG`, if set): what it says, then the caps on top.
pub fn filter(env: Option<&str>) -> EnvFilter {
    let base = env
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| EnvFilter::try_new(s).ok())
        .unwrap_or_else(|| EnvFilter::new("info"));
    CAPPED_TARGETS.iter().fold(base, |f, target| {
        f.add_directive(
            format!("{target}=info")
                .parse()
                .expect("a valid logging directive"),
        )
    })
}

/// Installs the global subscriber (also routes `log` records, which tungstenite uses).
pub fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(filter(std::env::var("RUST_LOG").ok().as_deref()))
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_traces_are_capped_whatever_rust_log_says() {
        for env in [
            Some("trace"),
            Some("tungstenite=trace"),
            Some("debug"),
            None,
        ] {
            let shown = filter(env).to_string();
            assert!(shown.contains("tungstenite=info"), "{env:?}: {shown}");
            assert!(shown.contains("tokio_tungstenite=info"), "{env:?}: {shown}");
        }
    }

    #[test]
    fn a_broken_rust_log_falls_back_to_info() {
        let shown = filter(Some("=[not valid")).to_string();
        assert!(shown.contains("info"), "{shown}");
    }
}
