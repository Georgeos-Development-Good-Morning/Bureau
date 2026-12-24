//! The Runtime's `Status` in a person's words (`bureau_core::standing`): the label, how bad it
//! is, a sentence and what to do. The tray's tooltip and the settings window draw it; the
//! command line prints `Status`'s own text, which has the same facts.

use bureau_core::command;
use bureau_core::link::{LinkError, Remedy};
use bureau_core::standing::{Severity, Standing};

use crate::{Status, Stopped};

/// Pair (again): what to do for every reason the board's token can't be used.
fn pair_todo() -> String {
    format!(
        "Pair with the board: Start menu > Bureau > Pair with the board, or run `{}`.",
        command::run("pair")
    )
}

/// Another companion has the board (`why`: who, in the link's words).
fn board_busy(why: impl Into<String>) -> Standing {
    Standing::new("Board busy", Severity::Attention, why)
        .to_do("Quit the other companion. This one asks again every 10 seconds.")
}

/// The board can't be reached now, and is asked again.
fn waiting(why: impl std::fmt::Display) -> Standing {
    Standing::new(
        "Waiting for the board",
        Severity::Working,
        format!("{why}; trying again."),
    )
}

/// How the companion is doing, given what the Runtime says.
pub fn of(status: &Status) -> Standing {
    match status {
        Status::Starting => Standing::starting(),
        Status::Connecting => {
            Standing::new("Connecting", Severity::Working, "Looking for your board.")
        }
        Status::SignedIn { .. } => Standing::new(
            "Connected",
            Severity::Good,
            "Connected to your board. This page updates every couple of seconds.",
        ),
        Status::Busy(who) => board_busy(who.as_str()),
        Status::CantSignIn(e) => cant_sign_in(e),
        Status::Retrying(why) => waiting(why),
        Status::Stopped(Stopped::AlreadyRunning) => {
            Standing::blocked(&Stopped::AlreadyRunning.to_string())
                .to_do("Quit the other companion, then choose Resume.")
        }
        Status::Stopped(why) => Standing::stopped(&why.to_string()),
    }
}

fn cant_sign_in(e: &LinkError) -> Standing {
    match (e, e.remedy()) {
        (LinkError::NotPaired, _) => Standing::new(
            "Not paired",
            Severity::Attention,
            "This computer isn't paired with a board yet.",
        )
        .to_do(pair_todo()),
        (_, Remedy::Pair) => {
            Standing::new("Pair again", Severity::Attention, e.to_string()).to_do(pair_todo())
        }
        (_, Remedy::Fix) => Standing::new("Can't sign in", Severity::Bad, e.to_string())
            .to_do("Fix this on the computer; it signs in by itself once it can."),
        (_, Remedy::Wait) => board_busy(e.to_string()),
        (_, Remedy::Retry) => waiting(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_has_a_label_a_severity_and_a_sentence() {
        let cases = [
            (Status::Starting, "Starting", Severity::Working),
            (Status::Connecting, "Connecting", Severity::Working),
            (
                Status::SignedIn { firmware: None },
                "Connected",
                Severity::Good,
            ),
            (
                Status::Busy("the board is busy with PC".into()),
                "Board busy",
                Severity::Attention,
            ),
            (
                Status::CantSignIn(LinkError::NotPaired),
                "Not paired",
                Severity::Attention,
            ),
            (
                Status::CantSignIn(LinkError::Refused("bad_token".into())),
                "Pair again",
                Severity::Attention,
            ),
            (
                Status::CantSignIn(LinkError::Certificate),
                "Pair again",
                Severity::Attention,
            ),
            (
                Status::CantSignIn(LinkError::Keychain("locked".into())),
                "Can't sign in",
                Severity::Bad,
            ),
            (
                Status::Retrying("couldn't reach the board".into()),
                "Waiting for the board",
                Severity::Working,
            ),
            (
                Status::Stopped(Stopped::AlreadyRunning),
                "Blocked",
                Severity::Attention,
            ),
            (
                Status::Stopped(Stopped::Crashed("x".into())),
                "Stopped",
                Severity::Bad,
            ),
        ];
        for (status, label, severity) in cases {
            let s = of(&status);
            assert_eq!(
                (s.label.as_str(), s.severity),
                (label, severity),
                "{status}"
            );
            assert!(!s.sentence.is_empty(), "{status}");
        }
    }

    /// What to do is what the link says to do about it, in the command that exists here.
    #[test]
    fn what_to_do_follows_the_links_remedy() {
        let pair = format!("`{}`", command::run("pair"));
        for e in [
            LinkError::NotPaired,
            LinkError::Certificate,
            LinkError::Refused("x".into()),
            LinkError::PairAgain("x".into()),
        ] {
            let todo = of(&Status::CantSignIn(e)).todo.expect("something to do");
            assert!(todo.contains(&pair), "{todo}");
        }
        assert!(of(&Status::Connecting).todo.is_none());
        assert!(of(&Status::Retrying("x".into())).todo.is_none());
    }
}
