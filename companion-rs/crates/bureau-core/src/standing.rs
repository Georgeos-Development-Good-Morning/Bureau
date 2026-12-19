//! How the companion is doing, in words a person reads: one place that turns what the Runtime
//! says (`bureau_runtime::standing` maps its `Status`), pause, another companion and a stop into a
//! label, how bad it is, a sentence and what to do. The settings window and the tray's tooltip
//! draw it as it is; nothing there works it out from other fields.
//!
//! Never a secret: only the Runtime's own sentences, which are written to be shown.

use serde::Serialize;

use crate::status::RunState;

/// How the companion is doing, for the colour of its dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Signed in and sending.
    Good,
    /// On its way: starting, connecting, waiting for the board to come back.
    Working,
    /// Waiting for the person: pair, or quit the other companion.
    Attention,
    /// Something is broken on this computer.
    Bad,
    /// Paused: nothing is wrong.
    Idle,
}

/// What the person sees of how the companion is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Standing {
    /// A word or two (the pill and the tray's tooltip).
    pub label: String,
    pub severity: Severity,
    /// What is happening, as a sentence.
    pub sentence: String,
    /// What to do about it, when there is something.
    pub todo: Option<String>,
}

impl Standing {
    pub fn new(label: &str, severity: Severity, sentence: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            severity,
            sentence: sentence.into(),
            todo: None,
        }
    }

    pub fn to_do(mut self, todo: impl Into<String>) -> Self {
        self.todo = Some(todo.into());
        self
    }

    pub fn starting() -> Self {
        Self::new("Starting", Severity::Working, "Starting up.")
    }

    pub fn paused() -> Self {
        Self::new(
            "Paused",
            Severity::Idle,
            "Paused. Nothing is sent until you resume. The board keeps its own clock, weather and list.",
        )
    }

    /// Another companion has this computer (`detail`: the Runtime's words for it).
    pub fn blocked(detail: &str) -> Self {
        let sentence = if detail.is_empty() {
            "Another companion is running."
        } else {
            detail
        };
        Self::new("Blocked", Severity::Attention, sentence)
    }

    pub fn stopped(detail: &str) -> Self {
        let sentence = if detail.is_empty() {
            "The companion stopped."
        } else {
            detail
        };
        Self::new("Stopped", Severity::Bad, sentence)
    }

    /// The standing of a companion the Runtime has said nothing of (yet): by its gate alone.
    pub fn of_gate(state: RunState, detail: &str) -> Self {
        match state {
            RunState::Running => Self::starting(),
            RunState::Paused => Self::paused(),
            RunState::Blocked => Self::blocked(detail),
            RunState::Stopped => Self::stopped(detail),
        }
    }

    /// The tray's tooltip: short (Windows shows 127 characters).
    pub fn tooltip(&self) -> String {
        match self.severity {
            Severity::Good => "Bureau".to_string(),
            _ => format!("Bureau ({})", self.label.to_lowercase()),
        }
    }
}

/// The name a feed has on the Status page. A feed this does not know keeps its own name.
pub fn feed_label(name: &str) -> String {
    match name {
        "stats" => "This PC",
        "media" => "Music",
        "lights" => "Lights",
        "claude" => "Claude",
        "transit" => "Transit",
        "github" => "GitHub",
        "uptime" => "Websites",
        "countdowns" => "Countdowns",
        "lyrics" => "Lyrics",
        "internet" => "Internet",
        "mic" => "Microphone",
        "display" => "Display",
        other => other,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gate_alone_says_what_it_is() {
        assert_eq!(Standing::of_gate(RunState::Paused, "").label, "Paused");
        let blocked = Standing::of_gate(RunState::Blocked, "another one");
        assert_eq!(
            (blocked.label.as_str(), blocked.sentence.as_str()),
            ("Blocked", "another one")
        );
        assert_eq!(
            Standing::of_gate(RunState::Stopped, "").sentence,
            "The companion stopped."
        );
        assert_eq!(
            Standing::of_gate(RunState::Running, "").severity,
            Severity::Working
        );
    }

    #[test]
    fn every_feed_has_a_label_and_an_unknown_one_keeps_its_name() {
        for name in [
            "stats",
            "media",
            "lights",
            "claude",
            "transit",
            "github",
            "uptime",
            "countdowns",
            "lyrics",
            "internet",
            "mic",
            "display",
        ] {
            assert_ne!(feed_label(name), name, "{name}");
        }
        assert_eq!(feed_label("something-new"), "something-new");
    }

    #[test]
    fn the_tooltip_names_what_is_not_well() {
        assert_eq!(Standing::paused().tooltip(), "Bureau (paused)");
        let good = Standing::new("Connected", Severity::Good, "ok");
        assert_eq!(good.tooltip(), "Bureau");
        assert!(Standing::stopped("x").tooltip().len() < 100);
    }
}
