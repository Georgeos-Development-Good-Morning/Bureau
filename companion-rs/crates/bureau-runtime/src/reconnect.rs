//! What the reconnect loop remembers from one attempt to the next, and what it does about each
//! ending. The loop (`runner`) keeps the sockets, the waiting and the cancel signal; it says how
//! an attempt ended and is told what to show, what to log and how long to wait. No clock and no
//! I/O here, so a whole evening of endings is a test. The backoff itself is the table of
//! `bureau_core::reconnect::next_step`.

use std::time::Duration;

use bureau_core::link::LinkError;
use bureau_core::reconnect::{BACKOFF_START, Level, Outcome, next_step};
use bureau_core::session::End;

use crate::Status;

/// How long to wait before reading unusable saved credentials again: not long, as the person may
/// be pairing right now.
const CREDENTIALS_RETRY: Duration = Duration::from_secs(5);

/// How an attempt to have a session ended.
#[derive(Debug)]
pub(crate) enum Ended {
    /// There was no session: the link failed, or there was nothing to sign in with.
    NoSession(LinkError),
    Session {
        end: End,
        /// None: the board never said `welcome`.
        signed_in_for: Option<Duration>,
    },
    /// The session's task panicked (the log says where, in the tray app).
    Crashed,
}

/// What the loop does next.
#[derive(Debug, PartialEq)]
pub(crate) struct Next {
    /// To log, in order.
    pub lines: Vec<(Level, String)>,
    pub status: Status,
    pub wait: Duration,
}

pub(crate) struct Reconnect {
    /// The backoff the next failure waits for.
    delay: Duration,
    yielding: bool,
    /// The token last signed in with, and whether that attempt's was another one than before.
    last_token: Option<String>,
    token_changed: bool,
    /// Who had the board, while nothing else happened since: the same one again is not news.
    last_busy: Option<String>,
    /// The credentials trouble last logged, while nothing else happened since: it is read again
    /// every few seconds, and logged once.
    last_credentials_error: Option<String>,
}

impl Reconnect {
    pub fn new() -> Self {
        Self {
            delay: BACKOFF_START,
            yielding: false,
            last_token: None,
            token_changed: false,
            last_busy: None,
            last_credentials_error: None,
        }
    }

    /// `hello`'s `yield`: another companion had the board, so this one asks only for a free one
    /// instead of taking it over.
    pub fn yielding(&self) -> bool {
        self.yielding
    }

    /// The board was reached, and this token is about to be sent to it.
    pub fn signing_in(&mut self, token: &str) {
        self.token_changed = self.last_token.as_deref().is_some_and(|t| t != token);
        self.last_token = Some(token.to_string());
    }

    pub fn ended(&mut self, ended: Ended) -> Next {
        // Not the board's refusal: there is nothing to retry against yet, so no backoff either.
        if let Ended::NoSession(e) = &ended
            && e.is_credentials()
        {
            return self.nothing_to_sign_in_with(e.clone());
        }
        self.last_credentials_error = None;
        let token_changed = std::mem::take(&mut self.token_changed);
        let mut lines = Vec::new();
        let mut signed_in_for = None;
        let (outcome, text, status) = match ended {
            Ended::Session {
                end,
                signed_in_for: lasted,
            } => {
                signed_in_for = lasted;
                // A welcome means the other companion let go of the board (or there never was
                // one), so the deferring ends.
                if lasted.is_some() && std::mem::take(&mut self.yielding) {
                    lines.push((
                        Level::Info,
                        "the other companion stopped; this one has the board again".into(),
                    ));
                }
                match end {
                    End::Closed => {
                        let text = "the board closed the connection".to_string();
                        (Outcome::Closed, text.clone(), Status::Retrying(text))
                    }
                    End::Busy(who) => (Outcome::Busy, who.clone(), Status::Busy(who)),
                    End::Refused(code) => (
                        Outcome::Auth,
                        format!("refused: {code}"),
                        Status::CantSignIn(LinkError::Refused(code)),
                    ),
                    End::Lost(why) => (Outcome::Lost, why.clone(), Status::Retrying(why)),
                }
            }
            Ended::Crashed => {
                let text = "the session crashed; see the log".to_string();
                (Outcome::Crashed, text.clone(), Status::Retrying(text))
            }
            Ended::NoSession(e @ LinkError::Certificate) => {
                (Outcome::Certificate, e.to_string(), Status::CantSignIn(e))
            }
            Ended::NoSession(e) => {
                let text = e.to_string();
                (Outcome::Lost, text.clone(), Status::Retrying(text))
            }
        };
        let step = next_step(
            outcome,
            self.delay,
            signed_in_for,
            self.yielding,
            token_changed,
            &text,
        );
        if outcome == Outcome::Busy {
            let news = self.last_busy.as_deref() != Some(&text);
            lines.push((if news { Level::Warn } else { Level::Debug }, text.clone()));
            if news && !self.yielding {
                lines.push((
                    Level::Info,
                    format!(
                        "waiting for the other companion to stop (checking every {} s)",
                        step.sleep.as_secs()
                    ),
                ));
            }
            self.last_busy = Some(text);
        } else {
            self.last_busy = None;
            if let Some(level) = step.level {
                let line = if step.detail.is_empty() {
                    text
                } else {
                    format!("{text}: {}", step.detail)
                };
                lines.push((level, line));
            }
        }
        self.yielding = step.keep_yielding;
        self.delay = step.delay;
        Next {
            lines,
            status,
            wait: step.sleep,
        }
    }

    fn nothing_to_sign_in_with(&mut self, e: LinkError) -> Next {
        self.last_busy = None;
        let text = format!("can't sign in: {e}");
        let mut lines = Vec::new();
        if self.last_credentials_error.as_deref() != Some(&text) {
            lines.push((Level::Warn, text.clone()));
            self.last_credentials_error = Some(text);
        }
        Next {
            lines,
            status: Status::CantSignIn(e),
            wait: CREDENTIALS_RETRY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "another companion (on PC-A)";
    const B: &str = "another companion (on PC-B)";
    const WAITING: &str = "waiting for the other companion to stop (checking every 10 s)";
    const FREE: &str = "the other companion stopped; this one has the board again";

    fn session(end: End, welcomed: bool, lasted: u64) -> Ended {
        Ended::Session {
            end,
            signed_in_for: welcomed.then(|| Duration::from_secs(lasted)),
        }
    }
    fn busy(who: &str) -> Ended {
        session(End::Busy(who.into()), false, 0)
    }
    fn refused() -> Ended {
        session(End::Refused("bad_token".into()), false, 0)
    }
    fn lost(why: &str) -> Ended {
        session(End::Lost(why.into()), false, 0)
    }
    fn unreachable() -> Ended {
        Ended::NoSession(LinkError::Unreachable("no route".into()))
    }

    /// The lines of one ending, as "LEVEL text".
    fn said(next: &Next) -> Vec<String> {
        next.lines
            .iter()
            .map(|(level, text)| format!("{level:?} {text}"))
            .collect()
    }

    fn secs(next: &Next) -> u64 {
        next.wait.as_secs()
    }

    #[test]
    fn an_unreachable_board_is_asked_less_and_less_until_a_session_held() {
        let mut r = Reconnect::new();
        let waits: Vec<u64> = (0..7).map(|_| secs(&r.ended(unreachable()))).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
        // a session that only just signed in is no reason to hurry
        assert_eq!(secs(&r.ended(session(End::Lost("x".into()), true, 5))), 30);
        // one that held is
        let next = r.ended(session(End::Lost("gone".into()), true, 60));
        assert_eq!(secs(&next), 1);
        assert_eq!(said(&next), ["Warn gone"]);
        assert_eq!(next.status, Status::Retrying("gone".into()));
        assert_eq!(secs(&r.ended(unreachable())), 2);
    }

    #[test]
    fn a_quiet_close_is_shown_and_not_logged_and_a_crash_is_an_error() {
        let mut r = Reconnect::new();
        let next = r.ended(session(End::Closed, true, 5));
        assert!(next.lines.is_empty());
        assert_eq!(
            next.status,
            Status::Retrying("the board closed the connection".into())
        );
        let next = r.ended(Ended::Crashed);
        assert_eq!(said(&next), ["Error the session crashed; see the log"]);
    }

    #[test]
    fn a_busy_board_is_news_once_and_waited_for_without_taking_it_over() {
        let mut r = Reconnect::new();
        assert!(!r.yielding(), "the first hello asks for the board");
        let next = r.ended(busy(A));
        assert_eq!(
            said(&next),
            [format!("Warn {A}"), format!("Info {WAITING}")]
        );
        assert_eq!((secs(&next), &next.status), (10, &Status::Busy(A.into())));
        assert!(r.yielding());
        assert_eq!(said(&r.ended(busy(A))), [format!("Debug {A}")]);
        // another one took its place: news, but the waiting isn't
        assert_eq!(said(&r.ended(busy(B))), [format!("Warn {B}")]);
        // a failure while waiting: quiet, still deferring
        assert_eq!(said(&r.ended(lost("x"))), ["Debug x"]);
        assert!(r.yielding());
        assert_eq!(said(&r.ended(busy(B))), [format!("Warn {B}")]);
        // it let go: said when that session ends, and the next hello asks for the board again
        let next = r.ended(session(End::Lost("x".into()), true, 60));
        assert_eq!(said(&next), [format!("Info {FREE}"), "Warn x".into()]);
        assert!(!r.yielding());
        assert_eq!(said(&r.ended(session(End::Closed, true, 1))), [""; 0]);
    }

    #[test]
    fn taken_over_by_another_companion_this_one_starts_deferring() {
        let mut r = Reconnect::new();
        r.ended(busy(A));
        // signed in, then replaced
        let next = r.ended(session(End::Busy(A.into()), true, 60));
        assert_eq!(said(&next), [format!("Info {FREE}"), format!("Debug {A}")]);
        assert!(r.yielding());
    }

    #[test]
    fn a_refused_token_waits_long_unless_it_is_a_new_one() {
        let mut r = Reconnect::new();
        r.signing_in("one");
        let next = r.ended(refused());
        assert_eq!(
            said(&next),
            ["Error refused: bad_token: the board rejected this computer; pair again"]
        );
        assert_eq!(secs(&next), 30);
        assert_eq!(
            next.status,
            Status::CantSignIn(LinkError::Refused("bad_token".into()))
        );
        // paired again meanwhile: the board may only just have saved the token
        r.signing_in("two");
        let next = r.ended(refused());
        assert!(said(&next)[0].starts_with("Info "), "{next:?}");
        assert_eq!(secs(&next), 1);
        r.signing_in("two");
        assert_eq!(secs(&r.ended(refused())), 30);
    }

    #[test]
    fn another_boards_certificate_ends_the_deferring_and_says_pair_again() {
        let mut r = Reconnect::new();
        r.ended(busy(A));
        let next = r.ended(Ended::NoSession(LinkError::Certificate));
        assert!(said(&next)[0].starts_with("Error "), "{next:?}");
        assert_eq!(secs(&next), 30);
        assert_eq!(next.status, Status::CantSignIn(LinkError::Certificate));
        assert!(!r.yielding());
    }

    #[test]
    fn credentials_that_cant_be_used_are_logged_once_and_looked_at_often() {
        let mut r = Reconnect::new();
        r.ended(unreachable());
        r.ended(unreachable());
        let unpaired = || Ended::NoSession(LinkError::NotPaired);
        let next = r.ended(unpaired());
        assert_eq!(
            said(&next),
            [format!("Warn can't sign in: {}", LinkError::NotPaired)]
        );
        assert_eq!(
            (secs(&next), &next.status),
            (5, &Status::CantSignIn(LinkError::NotPaired))
        );
        let next = r.ended(unpaired());
        assert!(next.lines.is_empty());
        assert_eq!(next.status, Status::CantSignIn(LinkError::NotPaired));
        // another trouble is news
        let other = LinkError::Keychain("locked".into());
        assert_eq!(said(&r.ended(Ended::NoSession(other))).len(), 1);
        // the backoff waits where it was
        assert_eq!(secs(&r.ended(unreachable())), 4);
        // and after anything else, the same trouble is news again
        assert_eq!(said(&r.ended(unpaired())).len(), 1);
    }

    /// The person unpaired and paired again while another companion had the board: that it
    /// (still) has it is news again, as after any other ending.
    #[test]
    fn a_busy_board_is_news_again_after_the_credentials_failed() {
        let mut r = Reconnect::new();
        r.ended(busy(A));
        r.ended(Ended::NoSession(LinkError::NotPaired));
        assert_eq!(said(&r.ended(busy(A))), [format!("Warn {A}")]);
    }
}
