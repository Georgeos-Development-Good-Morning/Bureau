//! Whether the microphone is muted, for the board's microphone key (`mic`).

use std::sync::Arc;
use std::time::Duration;

use bureau_core::feed::{Feed, Payload, Policy};
use serde_json::Value;

use crate::shortcut::ShortcutRunner;

/// Sends `mic` when the microphone is muted or unmuted, by the board's key or by anything else on
/// the computer. `muted` is null without a microphone: the board then marks nothing.
pub struct MicFeed {
    runner: Arc<dyn ShortcutRunner>,
}

impl MicFeed {
    pub fn new(runner: Arc<dyn ShortcutRunner>) -> Self {
        Self { runner }
    }
}

impl Feed for MicFeed {
    fn name(&self) -> &'static str {
        "mic"
    }

    fn policy(&self) -> Policy {
        Policy {
            dark: Some(Duration::from_secs(10)),
            ..Policy::new(Duration::from_secs(1))
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        vec![] // the key is a shortcut; the board marks it when this message comes
    }

    fn read(&mut self) -> Result<Option<Payload>, String> {
        let mut data = Payload::new();
        let muted = self.runner.mic_muted().map_or(Value::Null, Value::Bool);
        data.insert("muted".into(), muted);
        Ok(Some(data))
    }
}
