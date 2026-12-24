//! The microphone: whether it is muted (for the board's microphone key, `mic`), and muting it.
//!
//! The computer has up to two default microphones, the one programs record from and the one calls
//! use (often the same). What an OS says of each is `Mic`, which it lists as `Microphones`; the
//! rules over them are here, so they hold whatever the OS: muted only when every default
//! microphone is (a live one is never shown as muted), a key press mutes them all unless they are
//! all muted already, and a microphone that cannot be read or set is a failure, never a guess.

use std::sync::Arc;
use std::time::Duration;

use bureau_core::actions::ActionError;
use bureau_core::feed::{Feed, Payload, Policy, Reading, Round};
use serde_json::Value;

/// The microphone would not be muted or unmuted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotSet;

/// One default microphone, as its OS lets it be read and set.
pub trait Mic {
    /// None: it can't say.
    fn muted(&self) -> Option<bool>;
    fn set_muted(&self, muted: bool) -> Result<(), NotSet>;
}

/// What an OS offers: its default microphones, asked for every time (the person may change them).
pub trait Microphones: Send + Sync + 'static {
    fn defaults(&self) -> Vec<Box<dyn Mic>>;
}

/// Whether the microphone is muted: only when every default one is. None without a microphone, or
/// when one of them can't say.
pub fn muted(mics: &dyn Microphones) -> Option<bool> {
    let list = mics.defaults();
    if list.is_empty() {
        return None;
    }
    let mut all = true;
    for mic in &list {
        all &= mic.muted()?;
    }
    Some(all)
}

/// Mutes every default microphone, or unmutes them all when all are muted. If one fails, those
/// already changed are put back and the key has failed. "not found": there is no microphone.
pub fn toggle(mics: &dyn Microphones) -> Result<(), ActionError> {
    let list = mics.defaults();
    if list.is_empty() {
        return Err(ActionError::new("not found"));
    }
    let mut before = Vec::with_capacity(list.len());
    for mic in &list {
        before.push(mic.muted().ok_or_else(|| ActionError::new("failed"))?);
    }
    let target = !before.iter().all(|m| *m);
    for (done, mic) in list.iter().enumerate() {
        if mic.set_muted(target).is_err() {
            for (back, was) in list.iter().zip(&before).take(done) {
                // The key has failed whether or not this one goes back.
                let _ = back.set_muted(*was);
            }
            return Err(ActionError::new("failed"));
        }
    }
    Ok(())
}

/// Sends `mic` when the microphone is muted or unmuted, by the board's key or by anything else on
/// the computer. `muted` is null without a microphone: the board then marks nothing.
pub struct MicFeed {
    mics: Arc<dyn Microphones>,
}

impl MicFeed {
    pub fn new(mics: Arc<dyn Microphones>) -> Self {
        Self { mics }
    }
}

impl Feed for MicFeed {
    fn name(&self) -> &'static str {
        "mic"
    }

    fn label(&self) -> &'static str {
        "Microphone"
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

    fn round(&mut self, _round: &Round) -> Result<Reading, String> {
        let mut data = Payload::new();
        let muted = muted(&*self.mics).map_or(Value::Null, Value::Bool);
        data.insert("muted".into(), muted);
        Ok(Reading::of(Some(data)))
    }
}

/// A set of microphones for tests of what runs on them.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use std::sync::Mutex;

    /// Each: Some(muted), or None when it can't be read; `refuses` lists those that refuse to be set.
    pub struct Fake {
        pub state: Arc<Mutex<Vec<Option<bool>>>>,
        pub refuses: Vec<usize>,
        /// Every set, in order: (microphone, value).
        pub sets: Arc<Mutex<Vec<(usize, bool)>>>,
    }

    impl Fake {
        pub fn of(state: &[Option<bool>]) -> Self {
            Self {
                state: Arc::new(Mutex::new(state.to_vec())),
                refuses: Vec::new(),
                sets: Arc::default(),
            }
        }
        pub fn state(&self) -> Vec<Option<bool>> {
            self.state.lock().unwrap().clone()
        }
    }

    struct One {
        at: usize,
        fake: Arc<Mutex<Vec<Option<bool>>>>,
        sets: Arc<Mutex<Vec<(usize, bool)>>>,
        refuses: bool,
    }

    impl Mic for One {
        fn muted(&self) -> Option<bool> {
            self.fake.lock().unwrap()[self.at]
        }
        fn set_muted(&self, muted: bool) -> Result<(), NotSet> {
            if self.refuses {
                return Err(NotSet);
            }
            self.fake.lock().unwrap()[self.at] = Some(muted);
            self.sets.lock().unwrap().push((self.at, muted));
            Ok(())
        }
    }

    impl Microphones for Fake {
        fn defaults(&self) -> Vec<Box<dyn Mic>> {
            (0..self.state.lock().unwrap().len())
                .map(|at| {
                    Box::new(One {
                        at,
                        fake: self.state.clone(),
                        sets: self.sets.clone(),
                        refuses: self.refuses.contains(&at),
                    }) as Box<dyn Mic>
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::Fake;
    use super::*;

    const ON: Option<bool> = Some(false);
    const MUTED: Option<bool> = Some(true);
    const UNREADABLE: Option<bool> = None;

    #[test]
    fn muted_only_when_every_default_microphone_is() {
        for (state, want) in [
            (vec![], None),
            (vec![MUTED], Some(true)),
            (vec![ON], Some(false)),
            (vec![MUTED, MUTED], Some(true)),
            (vec![MUTED, ON], Some(false)),
            (vec![ON, MUTED], Some(false)),
            (vec![MUTED, UNREADABLE], None),
            (vec![UNREADABLE], None),
        ] {
            assert_eq!(muted(&Fake::of(&state)), want, "{state:?}");
        }
    }

    #[test]
    fn a_press_mutes_all_unless_all_are_muted() {
        for (before, after) in [
            (vec![ON], vec![MUTED]),
            (vec![MUTED], vec![ON]),
            (vec![ON, ON], vec![MUTED, MUTED]),
            (vec![MUTED, MUTED], vec![ON, ON]),
            (vec![MUTED, ON], vec![MUTED, MUTED]),
            (vec![ON, MUTED], vec![MUTED, MUTED]),
        ] {
            let mics = Fake::of(&before);
            assert_eq!(toggle(&mics), Ok(()), "{before:?}");
            assert_eq!(mics.state(), after, "{before:?}");
        }
    }

    #[test]
    fn no_microphone_is_not_found_and_an_unreadable_one_changes_nothing() {
        assert_eq!(toggle(&Fake::of(&[])), Err(ActionError::new("not found")));
        let mics = Fake::of(&[ON, UNREADABLE]);
        assert_eq!(toggle(&mics), Err(ActionError::new("failed")));
        assert!(mics.sets.lock().unwrap().is_empty(), "nothing was set");
    }

    #[test]
    fn if_the_second_fails_the_first_is_put_back() {
        let mut mics = Fake::of(&[ON, ON]);
        mics.refuses = vec![1];
        assert_eq!(toggle(&mics), Err(ActionError::new("failed")));
        assert_eq!(mics.state(), [ON, ON], "as it was");
        assert_eq!(*mics.sets.lock().unwrap(), [(0, true), (0, false)]);
        // and the first of a mixed pair goes back to what it was, not to the target's opposite
        let mut mics = Fake::of(&[MUTED, ON]);
        mics.refuses = vec![1];
        assert_eq!(toggle(&mics), Err(ActionError::new("failed")));
        assert_eq!(mics.state(), [MUTED, ON]);
    }

    #[test]
    fn the_feed_says_muted_or_nothing() {
        let read = |state: &[Option<bool>]| {
            MicFeed::new(Arc::new(Fake::of(state)))
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap()["muted"]
                .clone()
        };
        assert_eq!(read(&[MUTED]), Value::Bool(true));
        assert_eq!(read(&[MUTED, ON]), Value::Bool(false));
        assert_eq!(read(&[]), Value::Null);
    }
}
