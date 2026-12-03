//! What the reconnect loop does after each attempt, as a pure function (no sockets, no clock):
//! how long to wait, what to show, how loudly to log, whether to keep deferring to another
//! companion. A port of app.py `next_step`.

use std::time::Duration;

pub const BUSY_RETRY: Duration = Duration::from_secs(10);
pub const BACKOFF_START: Duration = Duration::from_secs(1);
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);
pub const REFUSED_RETRY: Duration = Duration::from_secs(30);
pub const STABLE_SESSION: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A session that ended quietly.
    Closed,
    /// Another companion has the board.
    Busy,
    /// Our token was refused (or our saved credentials are unusable).
    Auth,
    /// Not the board we paired with.
    Certificate,
    /// The connection failed or dropped.
    Lost,
    /// A bug.
    Crashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Busy,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// None leaves the shown state as it is.
    pub state: Option<State>,
    pub detail: String,
    pub sleep: Duration,
    /// The backoff for the attempt after the next one.
    pub delay: Duration,
    pub level: Option<Level>,
    pub keep_yielding: bool,
}

pub fn next_step(
    outcome: Outcome,
    delay: Duration,
    session: Option<Duration>,
    yielding: bool,
    credentials_changed: bool,
    detail: &str,
) -> Step {
    let mut delay = delay;
    let (mut state, mut message, mut level, mut keep) = (None, String::new(), None, yielding);
    match outcome {
        Outcome::Busy => {
            return Step {
                state: Some(State::Busy),
                detail: detail.to_string(),
                sleep: BUSY_RETRY,
                delay: BACKOFF_START,
                level: Some(Level::Warn),
                keep_yielding: true,
            };
        }
        Outcome::Auth => {
            keep = false;
            state = Some(State::Error);
            message = "the board rejected this computer; pair again".into();
            if credentials_changed {
                level = Some(Level::Info);
                delay = BACKOFF_START;
            } else {
                level = Some(Level::Error);
                delay = REFUSED_RETRY;
            }
        }
        Outcome::Certificate => {
            keep = false;
            state = Some(State::Error);
            message = "the board's certificate changed; pair again".into();
            level = Some(Level::Error);
            delay = REFUSED_RETRY;
        }
        Outcome::Lost => level = Some(if yielding { Level::Debug } else { Level::Warn }),
        Outcome::Crashed => level = Some(Level::Error),
        Outcome::Closed => {}
    }
    if session.is_some_and(|s| s >= STABLE_SESSION) {
        delay = BACKOFF_START;
    }
    Step {
        state,
        detail: message,
        sleep: delay,
        delay: (delay * 2).min(BACKOFF_MAX),
        level,
        keep_yielding: keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Level::*;
    use Outcome::*;

    fn s(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    type Case = (
        Outcome,
        f64,
        Option<f64>,
        bool,
        bool,
        (Option<State>, f64, f64, Option<Level>, bool),
    );

    const WHO: &str = "another companion (on GEORGE-PC)";

    #[test]
    fn matches_the_python_table() {
        // outcome, delay, session, yielding, credentials_changed -> state, sleep, next delay, level, keep yielding
        let cases: &[Case] = &[
            (
                Lost,
                1.0,
                None,
                false,
                false,
                (None, 1.0, 2.0, Some(Warn), false),
            ),
            (
                Lost,
                16.0,
                None,
                false,
                false,
                (None, 16.0, 30.0, Some(Warn), false),
            ),
            (
                Lost,
                30.0,
                None,
                false,
                false,
                (None, 30.0, 30.0, Some(Warn), false),
            ),
            (
                Lost,
                4.0,
                None,
                true,
                false,
                (None, 4.0, 8.0, Some(Debug), true),
            ),
            (
                Lost,
                8.0,
                Some(31.0),
                false,
                false,
                (None, 1.0, 2.0, Some(Warn), false),
            ),
            (
                Lost,
                8.0,
                Some(5.0),
                false,
                false,
                (None, 8.0, 16.0, Some(Warn), false),
            ),
            (
                Closed,
                2.0,
                Some(1.0),
                false,
                false,
                (None, 2.0, 4.0, None, false),
            ),
            (
                Crashed,
                2.0,
                None,
                false,
                false,
                (None, 2.0, 4.0, Some(Error), false),
            ),
            (
                Auth,
                1.0,
                None,
                true,
                false,
                (Some(State::Error), 30.0, 30.0, Some(Error), false),
            ),
            (
                Auth,
                8.0,
                None,
                false,
                true,
                (Some(State::Error), 1.0, 2.0, Some(Info), false),
            ),
            (
                Certificate,
                1.0,
                None,
                true,
                false,
                (Some(State::Error), 30.0, 30.0, Some(Error), false),
            ),
            (
                Busy,
                8.0,
                None,
                false,
                false,
                (Some(State::Busy), 10.0, 1.0, Some(Warn), true),
            ),
        ];
        for (outcome, delay, session, yielding, changed, want) in cases {
            let step = next_step(
                *outcome,
                s(*delay),
                session.map(s),
                *yielding,
                *changed,
                WHO,
            );
            if *outcome == Busy {
                assert_eq!(step.detail, WHO, "busy carries who has the board");
            }
            let got = (
                step.state,
                step.sleep.as_secs_f64(),
                step.delay.as_secs_f64(),
                step.level,
                step.keep_yielding,
            );
            assert_eq!(
                got, *want,
                "{outcome:?} delay={delay} session={session:?} yielding={yielding}"
            );
        }
    }

    #[test]
    fn error_states_say_pair_again() {
        for o in [Auth, Certificate] {
            assert!(
                next_step(o, s(1.0), None, false, false, "")
                    .detail
                    .contains("pair again")
            );
        }
    }
}
