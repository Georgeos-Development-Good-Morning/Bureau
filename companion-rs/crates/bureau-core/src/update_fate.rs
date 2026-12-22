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
    /// The firmware installed has the version the board ran before, so the old image says the
    /// same: that it runs and is not on trial proves nothing, and the trial itself was not seen
    /// to end (or the board restarted in the middle of it, which rolls it back).
    SameVersion,
    /// The same, but the look at the board before the install failed: it may have run this version.
    NotSeenBefore,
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
    /// The newest word of the board that says something, since it was last away.
    last: Option<Sighting>,
    spoke: bool,
    /// The version the board ran before the install is the one installed, or may be (nobody could
    /// say, and no other version has been seen since): see `Why::SameVersion`, `Why::NotSeenBefore`.
    same: bool,
    /// The board said before the install which version it ran.
    before_known: bool,
    /// The new firmware was seen on trial, and the board has not been away since.
    trial_seen: bool,
    /// The new firmware answered in a way that an old image of the same version would too.
    doubtful: bool,
    /// The board was on trial and went away: that restart rolled it back.
    trial_lost: bool,
    fate: Fate,
}

impl Following {
    /// An install of `expected` (the version in the image) has just been answered with `200`;
    /// `before` is the version the board ran when it was asked (None: it could not be asked, or
    /// did not say; it may then have run this very version).
    pub fn new(expected: &str, before: Option<&str>, limits: Limits) -> Self {
        Self {
            expected: expected.to_string(),
            limits,
            restarted: false,
            last: None,
            spoke: false,
            same: before.is_none_or(|b| b == expected),
            before_known: before.is_some(),
            trial_seen: false,
            doubtful: false,
            trial_lost: false,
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
                // What was seen before the board went away says nothing of why it is silent now,
                // and a restart during the trial has put the old firmware back.
                self.trial_lost |= self.trial_seen;
                (self.last, self.spoke, self.trial_seen, self.doubtful) =
                    (None, false, false, false);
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
                Some(true) => {
                    self.trial_seen = true;
                    Fate::OnTrial
                }
                // The old image of the same version says this too: only a trial seen to end,
                // with the board never away since, is the new one being kept.
                _ if self.same && !self.trial_seen => {
                    self.doubtful = true;
                    // On trial before and away since: the restart rolled it back, for certain.
                    if self.trial_lost {
                        Fate::Unknown(self.why_doubtful())
                    } else {
                        Fate::Restarting
                    }
                }
                Some(false) => Fate::Kept,
                None => Fate::InstalledUntold,
            }
        } else if restarted {
            Fate::GoneBack(firmware.clone())
        } else {
            self.same = false; // the version it ran before the install, and it is another one
            Fate::Restarting // the old firmware, before it restarted
        };
        self.last = Some(sighting);
    }

    fn why_doubtful(&self) -> Why {
        if self.before_known {
            Why::SameVersion
        } else {
            Why::NotSeenBefore
        }
    }

    /// What is made of everything seen, `after` the install. Past `DECIDE_WITHIN` what is not
    /// decided is `Unknown`.
    pub fn fate(&self, after: Duration) -> Fate {
        if self.fate.decided() || after < self.limits.decide_within {
            return self.fate.clone();
        }
        Fate::Unknown(match (&self.fate, &self.last) {
            (Fate::OnTrial, _) => Why::StillOnTrial,
            _ if self.doubtful => self.why_doubtful(),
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
        follow_from(Some(OLD), looks, at)
    }

    /// The same, for an install over `before`, the version the board ran before it.
    fn follow_from(before: Option<&str>, looks: &[(u64, Sighting)], at: Option<u64>) -> Fate {
        let mut f = Following::new(NEW, before, Limits::default());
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

    /// The same version reinstalled: the old image answers with the same version and trial false,
    /// so that is no proof. Only the trial itself seen to end counts.
    #[test]
    fn a_reinstall_is_kept_only_when_the_trial_was_seen_to_end() {
        let from = Some(NEW);
        let seen_end = [
            (3, Sighting::Absent),
            (9, running(NEW, Some(true))),
            (40, running(NEW, Some(false))),
        ];
        assert_eq!(follow_from(from, &seen_end, None), Fate::Kept);
        // A board that never restarted (or crashed and went back) answers the same, not on trial.
        let no_trial = [(3, Sighting::Absent), (9, running(NEW, Some(false)))];
        assert_eq!(follow_from(from, &no_trial, Some(60)), Fate::Restarting);
        assert_eq!(
            follow_from(from, &no_trial, Some(240)),
            Fate::Unknown(Why::SameVersion),
            "the trial window may have been missed between two looks"
        );
        // On trial, then away, then not on trial: it restarted during the trial, so it went back
        // (to the same version): not kept.
        let crashed = [
            (9, running(NEW, Some(true))),
            (20, Sighting::Absent),
            (30, running(NEW, Some(false))),
        ];
        assert_eq!(
            follow_from(from, &crashed, None),
            Fate::Unknown(Why::SameVersion)
        );
        // A board that doesn't say trial cannot tell it either.
        let untold = [(3, Sighting::Absent), (9, running(NEW, None))];
        assert_eq!(
            follow_from(from, &untold, Some(240)),
            Fate::Unknown(Why::SameVersion)
        );
        // A different version before: the old rule, a restart is proof enough.
        assert_eq!(follow_from(Some(OLD), &no_trial, None), Fate::Kept);
        assert!(!Fate::Unknown(Why::SameVersion).is_success());
    }

    /// The look before the install failed: the board may have run this very version, so what is no
    /// proof for a reinstall is none here either.
    #[test]
    fn a_board_not_seen_before_the_install_is_kept_only_on_the_same_proof() {
        let no_trial = [(3, Sighting::Absent), (9, running(NEW, Some(false)))];
        assert_eq!(follow_from(None, &no_trial, Some(60)), Fate::Restarting);
        let fate = follow_from(None, &no_trial, Some(240));
        assert_eq!(fate, Fate::Unknown(Why::NotSeenBefore));
        assert!(!fate.is_success());
        // The trial seen to end is proof.
        let seen_end = [
            (3, Sighting::Absent),
            (9, running(NEW, Some(true))),
            (40, running(NEW, Some(false))),
        ];
        assert_eq!(follow_from(None, &seen_end, None), Fate::Kept);
        // On trial, away, then not on trial: rolled back to the same version.
        let crashed = [
            (9, running(NEW, Some(true))),
            (20, Sighting::Absent),
            (30, running(NEW, Some(false))),
        ];
        assert_eq!(
            follow_from(None, &crashed, None),
            Fate::Unknown(Why::NotSeenBefore)
        );
        // The old firmware seen before the restart answers what the first look could not.
        let old_seen = [
            (1, running(OLD, Some(false))),
            (3, Sighting::Absent),
            (9, running(NEW, Some(false))),
        ];
        assert_eq!(follow_from(None, &old_seen, None), Fate::Kept);
    }

    /// After the board was away, what was seen before it doesn't say why it is silent for good.
    #[test]
    fn silence_after_a_restart_is_no_answer_whatever_was_seen_before() {
        let end = Some(240);
        let old = [(1, running(OLD, Some(false))), (4, Sighting::Absent)];
        assert_eq!(follow(&old, end), Fate::Unknown(Why::NoAnswer));
        let mute = [(1, Sighting::Mute), (4, Sighting::Absent)];
        assert_eq!(follow(&mute, end), Fate::Unknown(Why::NoAnswer));
        // On trial and then gone (a look that failed is the same): still the trial's, as nothing
        // says it ended.
        let trial = [(9, running(NEW, Some(true))), (20, Sighting::Absent)];
        assert_eq!(follow(&trial, end), Fate::Unknown(Why::StillOnTrial));
        // Seen again after being away: that sighting gives the reason, as before.
        let again = [(1, Sighting::Absent), (9, Sighting::Mute)];
        assert_eq!(follow(&again, end), Fate::Unknown(Why::Mute));
    }

    #[test]
    fn what_is_decided_stays_decided() {
        let mut f = Following::new(NEW, Some(OLD), Limits::default());
        f.see(s(9), running(NEW, Some(false)));
        f.see(s(130), running(OLD, Some(false)));
        assert_eq!(f.fate(s(131)), Fate::Kept);
        assert_eq!(f.fate(s(500)), Fate::Kept, "time doesn't undo it");
    }
}
