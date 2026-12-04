//! Log setup shared by the CLI and the later tray app.
//!
//! `RUST_LOG=trace` must never print the token: tungstenite's frame traces include the `hello`
//! frame. A cap on those targets, applied as a filter of its own next to the `RUST_LOG` one,
//! drops their events more verbose than INFO whatever `RUST_LOG` says, including directives for
//! one of their modules (`RUST_LOG=tungstenite::protocol=trace`), which a plain `EnvFilter`
//! directive for `tungstenite` would lose to.

use tracing::{Event, Level, Metadata, Subscriber};
use tracing_log::NormalizeEvent;
pub use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Filter, SubscriberExt};
use tracing_subscriber::{EnvFilter, Layer, filter::FilterExt};

/// Crates whose trace output can carry frame or header contents (the token travels in `hello`
/// and in `X-Bureau-Token`).
/// reqwest and its HTTP layers can print request headers, which carry `X-Bureau-Token`.
pub const CAPPED_CRATES: &[&str] = &[
    "tungstenite",
    "tokio_tungstenite",
    "reqwest",
    "hyper",
    "hyper_util",
    // the tray app's window layers: their traces can carry IPC request contents (a secret
    // typed in the settings window) should tauri's `tracing` feature ever be turned on
    "tauri",
    "wry",
    "tao",
];

fn is_capped(target: &str) -> bool {
    CAPPED_CRATES.iter().any(|c| {
        target
            .strip_prefix(c)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    })
}

/// Drops events of the capped crates more verbose than INFO. Events that arrive through the
/// `log` crate (tungstenite uses it) carry their real target in a field, so the check looks at
/// the normalized metadata, not just the callsite's.
struct Cap;

impl<S: Subscriber> Filter<S> for Cap {
    fn enabled(&self, _meta: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        true // a log-bridged event's real target is only known per event
    }

    fn event_enabled(&self, event: &Event<'_>, _cx: &Context<'_, S>) -> bool {
        let normalized = event.normalized_metadata();
        let meta = normalized.as_ref().unwrap_or_else(|| event.metadata());
        !(is_capped(meta.target()) && *meta.level() > Level::INFO)
    }
}

/// What `RUST_LOG` says (`env` is its value), `info` if unset or unusable.
fn env_filter(env: Option<&str>) -> EnvFilter {
    env.filter(|s| !s.trim().is_empty())
        .and_then(|s| EnvFilter::try_new(s).ok())
        .unwrap_or_else(|| EnvFilter::new("info"))
}

/// The subscriber: the `RUST_LOG` filter and the cap, writing to `writer`.
pub fn subscriber<W>(env: Option<&str>, writer: W) -> impl Subscriber + Send + Sync + 'static
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_filter(env_filter(env).and(Cap));
    tracing_subscriber::registry().with(layer)
}

/// Installs the global subscriber (also routes `log` records, which tungstenite uses).
pub fn init_logging() {
    init_logging_to(std::io::stdout);
}

/// The same, writing to `writer` (the tray app has no console and writes to a file).
pub fn init_logging_to<W>(writer: W)
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    use tracing_subscriber::util::SubscriberInitExt;
    subscriber(std::env::var("RUST_LOG").ok().as_deref(), writer).init();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Buf {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buf {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    const ENVS: &[&str] = &[
        "trace",
        "tungstenite=trace",
        "tungstenite::protocol=trace",
        "tokio_tungstenite::compat=trace",
        "debug",
    ];

    fn run(env: &str, emit: impl FnOnce()) -> String {
        let buf = Buf::default();
        let writer = buf.clone();
        let sub = subscriber(Some(env), move || writer.clone());
        tracing::subscriber::with_default(sub, emit);
        buf.text()
    }

    #[test]
    fn frame_traces_never_appear_whatever_rust_log_says() {
        for env in ENVS {
            for target in [
                "tungstenite",
                "tungstenite::protocol",
                "tokio_tungstenite::compat",
            ] {
                let shown = match target {
                    "tungstenite" => run(env, || {
                        tracing::trace!(target: "tungstenite", "SECRET");
                        tracing::debug!(target: "tungstenite", "SECRET");
                    }),
                    "tungstenite::protocol" => run(env, || {
                        tracing::trace!(target: "tungstenite::protocol", "SECRET");
                        tracing::debug!(target: "tungstenite::protocol", "SECRET");
                    }),
                    _ => run(env, || {
                        tracing::trace!(target: "tokio_tungstenite::compat", "SECRET");
                        tracing::debug!(target: "tokio_tungstenite::compat", "SECRET");
                    }),
                };
                assert!(
                    !shown.contains("SECRET"),
                    "RUST_LOG={env} target={target}: {shown}"
                );
            }
        }
    }

    #[test]
    fn info_from_those_targets_still_shows() {
        for env in ENVS {
            // RUST_LOG naming one module enables that module only, so emit from the one it names.
            let shown = run(env, || {
                tracing::info!(target: "tungstenite::protocol", "VISIBLE");
                tracing::info!(target: "tokio_tungstenite::compat", "VISIBLE");
            });
            assert!(shown.contains("VISIBLE"), "RUST_LOG={env}: {shown}");
        }
    }

    #[test]
    fn other_targets_follow_rust_log() {
        let shown = run(
            "trace",
            || tracing::trace!(target: "bureau_core::link", "OURS"),
        );
        assert!(shown.contains("OURS"), "{shown}");
        let quiet = run(
            "warn",
            || tracing::info!(target: "bureau_core::link", "OURS"),
        );
        assert!(!quiet.contains("OURS"), "{quiet}");
    }

    #[test]
    fn crate_names_are_matched_whole() {
        assert!(is_capped("tungstenite") && is_capped("tungstenite::protocol"));
        assert!(is_capped("tokio_tungstenite") && is_capped("tokio_tungstenite::compat"));
        assert!(!is_capped("tungstenite_extras") && !is_capped("bureau_core::tungstenite"));
    }

    #[test]
    fn a_broken_rust_log_falls_back_to_info() {
        let shown = run("=[not valid", || tracing::info!("FALLBACK"));
        assert!(shown.contains("FALLBACK"), "{shown}");
    }
}
