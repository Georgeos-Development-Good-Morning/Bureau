//! What the board can ask for (PROTOCOL.md `action`) and how the answer is worded.

/// A reason the board shows ("Failed · not found"). Always one of PROTOCOL.md's standard
/// reasons, written for the board: never a path, a command line or anything from the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionError(pub &'static str);

impl ActionError {
    pub const fn new(reason: &'static str) -> Self {
        Self(reason)
    }
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
}
