//! What became of an update: the one place that reads what the board says after an install and
//! decides (PROTOCOL.md, "What became of an update").
//!
//! After `200` the board restarts into the new image on trial. It is kept once it has run for
//! 30 s, on Wi-Fi, with its web server up and its screen working; until then any restart brings
//! the old firmware back, and a screen that hangs is restarted by the board itself from 120 s
//! after start-up. Without Wi-Fi nothing is rolled back: the new firmware stays on trial until
//! something restarts the board. So the answer is not in the first thing the board says.
//!
//! `Following` is given each look at the board (`Sighting`) with the time since the install, and
//! says what it makes of them all (`Fate`). It reads no clock and opens no connection, so every
//! ending is a plain test; `ota::look_at_board` makes a sighting from one `hello`, and
//! `bureau update` asks again until the fate is decided.

use std::time::Duration;

/// How long after the install a fate must be decided: past it, what is still not known is
/// `Unknown`. Longer than a board that hangs needs to restart itself (120 s after start-up, then
/// the start-up again) and be seen on the old firmware.
pub const DECIDE_WITHIN: Duration = Duration::from_secs(240);

/// The board that is still on the old firmware this long after the install has restarted, the
/// restart having fallen between two looks (the board takes a few seconds, a look is every few).
pub const RESTART_WITHIN: Duration = Duration::from_secs(20);

/// The two times above. Tests with a board of their own make them short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub decide_within: Duration,
    pub restart_within: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            decide_within: DECIDE_WITHIN,
            restart_within: RESTART_WITHIN,
        }
    }
}

/// One look at the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sighting {
    /// `welcome` or `busy` that names the firmware, and `trial` when it says (`None`: this
    /// firmware doesn't say, which is not "kept").
    Running {
        firmware: String,
        trial: Option<bool>,
    },
    /// The board is up and doesn't say which firmware: `busy` without `firmware` (another
    /// companion has it), or a refused sign-in.
    Mute,
    /// No connection: the board is restarting, or gone.
    Absent,
}

/// What became of the update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// Nothing yet shows the new firmware: the board is restarting, or has not yet.
    Restarting,
    /// The new firmware runs and is not kept yet: ask again.
    OnTrial,
    /// The new firmware runs and the board says it is kept.
    Kept,
    /// The board restarted onto another firmware than the one installed.
    GoneBack(String),
    /// The new firmware runs, and this firmware doesn't say whether it is kept.
    InstalledUntold,
    /// Past `DECIDE_WITHIN` with no answer: never a success.
    Unknown(Why),
}

/// Why a fate is `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The board never answered.
    NoAnswer,
    /// The board answered, but never said which firmware runs (another companion has it).
    Mute,
    /// The new firmware was still on trial when the time was up (it stays so without Wi-Fi).
    StillOnTrial,
    /// Only the old firmware was seen and no restart was ever shown.
    NoRestart,
}

impl Fate {
    /// Nothing more will change it: the person has the answer.
    pub fn decided(&self) -> bool {
        !matches!(self, Fate::Restarting | Fate::OnTrial)
    }

    /// Whether `bureau update` ends well: the new firmware is kept, or runs on a board that has no
    /// word for it. Gone back and unknown are never success.
    pub fn is_success(&self) -> bool {
        matches!(self, Fate::Kept | Fate::InstalledUntold)
    }
}

/// Follows one install.
#[derive(Debug, Clone)]
pub struct Following {
    expected: String,
    limits: Limits,
    /// The board was seen away, or on the new firmware: whatever it says now is after its restart.
    restarted: bool,
    /// The newest word of the board that says something.
    last: Option<Sighting>,
    spoke: bool,
    fate: Fate,
}

impl Following {
    /// An install of `expected` (the version in the image) has just been answered with `200`.
    pub fn new(expected: &str, limits: Limits) -> Self {
        Self {
            expected: expected.to_string(),
            limits,
            restarted: false,
            last: None,
            spoke: false,
            fate: Fate::Restarting,
        }
    }

    /// The board was looked at `after` the install.
    pub fn see(&mut self, after: Duration, sighting: Sighting) {
        if self.fate.decided() {
            return; // what is settled is not unsettled by a later look
        }
        match &sighting {
            Sighting::Absent => {
                self.restarted = true;
                return;
            }
            Sighting::Mute => {
                self.spoke = true;
                self.last = Some(sighting);
                return;
            }
            Sighting::Running { .. } => self.spoke = true,
        }
        let Sighting::Running { firmware, trial } = &sighting else {
            return;
        };
        let restarted = self.restarted || after >= self.limits.restart_within;
        self.fate = if *firmware == self.expected {
            self.restarted = true; // the new firmware runs: any other after this is a return
            match trial {
                Some(false) => Fate::Kept,
                Some(true) => Fate::OnTrial,
                None => Fate::InstalledUntold,
            }
        } else if restarted {
            Fate::GoneBack(firmware.clone())
        } else {
            Fate::Restarting // the old firmware, before it restarted
        };
        self.last = Some(sighting);
    }

    /// What is made of everything seen, `after` the install. Past `DECIDE_WITHIN` what is not
    /// decided is `Unknown`.
    pub fn fate(&self, after: Duration) -> Fate {
        if self.fate.decided() || after < self.limits.decide_within {
            return self.fate.clone();
        }
        Fate::Unknown(match (&self.fate, &self.last) {
            (Fate::OnTrial, _) => Why::StillOnTrial,
            (_, Some(Sighting::Running { .. })) => Why::NoRestart,
            _ if self.spoke => Why::Mute,
            _ => Why::NoAnswer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: &str = "0.4.8200";
    const OLD: &str = "0.4.8117";

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn running(firmware: &str, trial: Option<bool>) -> Sighting {
        Sighting::Running {
            firmware: firmware.into(),
            trial,
        }
    }

    /// Looks at the board as listed (seconds after the install) and says what it made of them
    /// at the last one, or at `at` when given.
    fn follow(looks: &[(u64, Sighting)], at: Option<u64>) -> Fate {
        let mut f = Following::new(NEW, Limits::default());
        for (t, look) in looks {
            f.see(s(*t), look.clone());
        }
        f.fate(s(at.unwrap_or_else(|| looks.last().map_or(0, |l| l.0))))
    }

    #[test]
    fn nothing_seen_is_restarting_until_the_time_is_up() {
        assert_eq!(follow(&[], Some(1)), Fate::Restarting);
        assert_eq!(follow(&[(3, Sighting::Absent)], Some(10)), Fate::Restarting);
        assert_eq!(
            follow(&[(3, Sighting::Absent)], Some(240)),
            Fate::Unknown(Why::NoAnswer),
            "a board that never comes back is not a success"
        );
    }

    #[test]
    fn the_new_version_not_on_trial_is_kept() {
        let looks = [
            (3, Sighting::Absent),
            (9, running(NEW, Some(false))),
            (12, Sighting::Absent), // later words change nothing
        ];
        assert_eq!(follow(&looks, None), Fate::Kept);
        assert!(Fate::Kept.is_success());
    }

    #[test]
    fn the_new_version_on_trial_is_asked_about_again_until_it_is_kept() {
        let on_trial = [(3, Sighting::Absent), (9, running(NEW, Some(true)))];
        assert_eq!(follow(&on_trial, None), Fate::OnTrial);
        assert!(!Fate::OnTrial.decided());
        let mut kept = on_trial.to_vec();
        kept.push((40, running(NEW, Some(false))));
        assert_eq!(follow(&kept, None), Fate::Kept);
    }

    #[test]
    fn a_trial_that_never_ends_is_unknown_at_the_end_never_success() {
        // No Wi-Fi: it stays on trial until something restarts the board.
        let looks = [
            (9, running(NEW, Some(true))),
            (239, running(NEW, Some(true))),
        ];
        assert_eq!(follow(&looks, Some(239)), Fate::OnTrial);
        let fate = follow(&looks, Some(240));
        assert_eq!(fate, Fate::Unknown(Why::StillOnTrial));
        assert!(fate.decided() && !fate.is_success());
    }

    #[test]
    fn another_version_after_the_restart_is_gone_back() {
        // The board was seen away, then on the old firmware.
        let looks = [(3, Sighting::Absent), (130, running(OLD, Some(false)))];
        assert_eq!(follow(&looks, None), Fate::GoneBack(OLD.into()));
        assert!(!Fate::GoneBack(OLD.into()).is_success());
    }

    #[test]
    fn the_old_version_seen_before_the_board_has_restarted_is_not_gone_back() {
        // The install was answered and the board is still the old one, for the moment.
        assert_eq!(
            follow(&[(1, running(OLD, Some(false)))], None),
            Fate::Restarting
        );
        // It goes away, and comes back on the new one: kept, whatever was seen before.
        let looks = [
            (1, running(OLD, Some(false))),
            (4, Sighting::Absent),
            (12, running(NEW, Some(false))),
        ];
        assert_eq!(follow(&looks, None), Fate::Kept);
        // A restart that fell between two looks: the old one after the grace is a return.
        assert_eq!(
            follow(&[(RESTART_WITHIN.as_secs(), running(OLD, None))], None),
            Fate::GoneBack(OLD.into())
        );
        // And one that was never shown is not made up: the old firmware all the time, no word of
        // a restart before the time is up, is unknown (the grace makes it a return before that).
        assert_eq!(
            follow(&[(1, running(OLD, None))], Some(10)),
            Fate::Restarting
        );
    }

    #[test]
    fn new_then_old_is_gone_back_though_the_board_was_never_seen_away() {
        let looks = [
            (9, running(NEW, Some(true))),
            (60, running(OLD, Some(false))),
        ];
        assert_eq!(follow(&looks, None), Fate::GoneBack(OLD.into()));
    }

    #[test]
    fn a_board_that_does_not_say_trial_is_installed_not_kept() {
        let looks = [(3, Sighting::Absent), (9, running(NEW, None))];
        let fate = follow(&looks, None);
        assert_eq!(fate, Fate::InstalledUntold);
        assert!(fate.is_success() && fate != Fate::Kept);
    }

    #[test]
    fn busy_with_the_firmware_is_an_answer_and_without_it_is_not() {
        // `busy` names the firmware and trial like `welcome`: the same sighting.
        let looks = [(3, Sighting::Absent), (9, running(NEW, Some(false)))];
        assert_eq!(follow(&looks, None), Fate::Kept);
        // `busy` that says nothing of the firmware decides nothing, and at the end it is unknown.
        let mute = [
            (3, Sighting::Absent),
            (9, Sighting::Mute),
            (30, Sighting::Mute),
        ];
        assert_eq!(follow(&mute, None), Fate::Restarting);
        assert_eq!(follow(&mute, Some(240)), Fate::Unknown(Why::Mute));
        // Busy during the trial, then kept: still an answer.
        let during = [
            (9, running(NEW, Some(true))),
            (20, Sighting::Mute),
            (45, running(NEW, Some(false))),
        ];
        assert_eq!(follow(&during, None), Fate::Kept);
    }

    #[test]
    fn a_board_seen_only_on_the_old_firmware_without_a_restart_ends_unknown() {
        // Looked at only until the grace, never again: past the time it is unknown.
        let looks = [(1, running(OLD, Some(false)))];
        assert_eq!(follow(&looks, Some(240)), Fate::Unknown(Why::NoRestart));
    }

    #[test]
    fn what_is_decided_stays_decided() {
        let mut f = Following::new(NEW, Limits::default());
        f.see(s(9), running(NEW, Some(false)));
        f.see(s(130), running(OLD, Some(false)));
        assert_eq!(f.fate(s(131)), Fate::Kept);
        assert_eq!(f.fate(s(500)), Fate::Kept, "time doesn't undo it");
    }
}
