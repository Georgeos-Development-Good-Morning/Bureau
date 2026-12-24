//! What is known of a Govee light, whichever way it is reached (LAN, Bluetooth): what it was
//! last heard to be, what was asked of it since, and the rules that follow from both. Pure: no
//! sockets, no clock of its own.
//!
//! - **Heard and asked.** A light is only ever *reported* as what it was heard to be. The LAN's
//!   commands are unacknowledged UDP, so what was asked is only a guess at what the light is
//!   now: it decides the next tap (two toggles in a row go on, then off) and what a flash puts
//!   back, and it is never sent to the board as confirmed.
//! - **Which is newer.** A reading is older than a tap that was asked after the reading was
//!   requested: it is ignored (`Light::heard`). Counted in asks, not in time: the clock may stand
//!   still for a few milliseconds.
//! - **What lights a light.** A colour, a white, a brightness or a scene sent to a light that is
//!   not known to be on is preceded by "on" (`plan`).
//! - **One tap at a time** per light is the kind's to keep (`Turns`): two taps that both start
//!   from "off" would both send "on".
//! - **A flash borrows a light** (`Borrow`): the state it had is noted, the flash's colour is an
//!   ordinary tap, and `put_back` gives the taps that make it what it was, unless the person
//!   tapped it meanwhile: what they asked for stands.

use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use bureau_core::lights::Tap;
use bureau_core::per_key::PerKey;

use crate::govee::{Hue, Status};

/// What was asked of a light is taken for what it is for this long, while no reading that began
/// after the asking says otherwise (a UDP command can be lost).
pub const ASK_HOLDS: Duration = Duration::from_secs(10);

/// What a light that was never heard from is taken to be, to decide a first tap.
pub const UNHEARD: Status = Status {
    on: false,
    brightness: 100,
    hue: None,
};

/// One command to a light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Power(bool),
    /// 1-100.
    Brightness(u8),
    /// A colour or a white.
    Colour(Hue),
}

/// What a tap comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// In the order they are sent: "on" first when the light had to be woken.
    pub cmds: Vec<Cmd>,
    /// A scene is also run (by the kind: cloud scene or built-in code), after `cmds`.
    pub scene: bool,
    /// What the light is taken to be once they are sent.
    pub becomes: Status,
}

/// The commands for `tap` (None: a scene) on a light believed to be `believed`. None: it is not
/// a tap a Govee light takes (`run`).
pub fn plan(believed: Option<Status>, tap: Option<Tap>) -> Option<Plan> {
    let mut becomes = believed.unwrap_or(UNHEARD);
    let wake = !becomes.on;
    let mut cmds = Vec::new();
    let mut scene = false;
    match tap {
        Some(Tap::Toggle | Tap::On | Tap::Off) => {
            let on = match tap {
                Some(Tap::Toggle) => !becomes.on,
                other => other == Some(Tap::On),
            };
            becomes.on = on;
            cmds.push(Cmd::Power(on));
            return Some(Plan {
                cmds,
                scene,
                becomes,
            });
        }
        Some(Tap::Bri(v)) => {
            becomes.brightness = v;
            cmds.push(Cmd::Brightness(v));
        }
        Some(Tap::Rgb(r, g, b)) => {
            becomes.hue = Some(Hue::Color(r, g, b));
            cmds.push(Cmd::Colour(Hue::Color(r, g, b)));
        }
        Some(Tap::Kelvin(k)) => {
            becomes.hue = Some(Hue::Kelvin(k));
            cmds.push(Cmd::Colour(Hue::Kelvin(k)));
        }
        Some(Tap::Run) => return None,
        None => {
            // The light says which scene it shows only when it is next heard from.
            becomes.hue = None;
            scene = true;
        }
    }
    if wake {
        cmds.insert(0, Cmd::Power(true));
        becomes.on = true;
    }
    Some(Plan {
        cmds,
        scene,
        becomes,
    })
}

/// What the person asked of a light while a flash had it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    Nothing,
    /// On, or a brightness: it gets its own colour back and stays on.
    WantedOn,
    /// Off: it gets its own colour back, or it would come on in the alert's, and is off again.
    WantedOff,
    /// A toggle (its outcome is the light's to know), a colour or a scene: hands off.
    Theirs,
}

/// A light a flash has borrowed: what it was before (on or off, and a colour or a white), and
/// what the person asked of it since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Borrow {
    on: bool,
    hue: Hue,
    since: Since,
}

impl Borrow {
    /// None: a light showing no one colour (a scene, or never heard) can't be put back.
    pub fn of(before: Status) -> Option<Self> {
        Some(Self {
            on: before.on,
            hue: before.hue?,
            since: Since::Nothing,
        })
    }

    /// The person tapped the light (`None`: a scene) while the flash had it.
    pub fn tapped(&mut self, tap: Option<Tap>) {
        self.since = match tap {
            Some(Tap::On | Tap::Bri(_)) if self.since != Since::Theirs => Since::WantedOn,
            Some(Tap::Off) if self.since != Since::Theirs => Since::WantedOff,
            _ => Since::Theirs,
        };
    }

    /// The taps that give the light back: its own colour or white, then off if it is to be off
    /// (brightness was never touched). None at all when the person took it over.
    pub fn put_back(&self) -> Vec<Tap> {
        let off = match self.since {
            Since::Theirs => return Vec::new(),
            Since::WantedOn => false,
            Since::WantedOff => true,
            Since::Nothing => !self.on,
        };
        let mut taps = vec![match self.hue {
            Hue::Color(r, g, b) => Tap::Rgb(r, g, b),
            Hue::Kelvin(k) => Tap::Kelvin(k),
        }];
        if off {
            taps.push(Tap::Off);
        }
        taps
    }
}

/// One light: what was heard of it and what was asked since. `S` is what a kind knows of a light
/// (the LAN's `Status`; over Bluetooth also the mode it is in).
#[derive(Debug, Clone)]
pub struct Light<S: Copy> {
    heard: Option<(S, Instant)>,
    asked: Option<(S, Instant)>,
    asks: u64,
}

impl<S: Copy> Default for Light<S> {
    fn default() -> Self {
        Self {
            heard: None,
            asked: None,
            asks: 0,
        }
    }
}

impl<S: Copy> Light<S> {
    /// A light heard from at `at`, nothing asked since.
    pub fn heard_at(status: S, at: Instant) -> Self {
        Self {
            heard: Some((status, at)),
            ..Self::default()
        }
    }

    /// How many asks there have been: taken when a reading is requested, given back with it.
    pub fn asks(&self) -> u64 {
        self.asks
    }

    /// A reading that was requested when `asked_before` asks had been made. False: a tap was
    /// asked since, so the reading is older than it and is ignored.
    pub fn heard(&mut self, status: S, asked_before: u64, now: Instant) -> bool {
        if asked_before != self.asks {
            return false;
        }
        self.heard = Some((status, now));
        self.asked = None; // it began after the last ask: it is what the light says
        true
    }

    /// Something was asked, without the light saying it was done (UDP). Never reported.
    pub fn asked(&mut self, becomes: S, now: Instant) {
        self.asks += 1;
        self.asked = Some((becomes, now));
    }

    /// The light itself acknowledged what was asked (Bluetooth): that is what it is, and any
    /// reading begun before is older.
    pub fn confirmed(&mut self, status: S, now: Instant) {
        self.asks += 1;
        self.asked = None;
        self.heard = Some((status, now));
    }

    /// What the board may be told: what was heard, and when. Never what was only asked.
    pub fn reported(&self) -> Option<(S, Instant)> {
        self.heard
    }

    /// What the light is taken to be for deciding the next tap: what was asked while it still
    /// holds, else what was heard (however long ago).
    pub fn believed(&self, now: Instant) -> Option<S> {
        self.asked
            .filter(|(_, at)| now.saturating_duration_since(*at) < ASK_HOLDS)
            .map(|(s, _)| s)
            .or(self.heard.map(|(s, _)| s))
    }

    /// What a flash puts back: what was asked while that holds (a tap just before the flash is
    /// not undone), else what was heard, if `fresh` says it still counts.
    pub fn restorable(&self, now: Instant, fresh: impl Fn(Instant) -> bool) -> Option<S> {
        let asked = self
            .asked
            .filter(|(_, at)| now.saturating_duration_since(*at) < ASK_HOLDS);
        match (asked, self.heard) {
            (Some((s, _)), _) => Some(s),
            (None, Some((s, at))) if fresh(at) => Some(s),
            _ => None,
        }
    }
}

/// One tap at a time per light: the lock a kind holds from reading what a light is believed to be
/// to sending what follows (over Bluetooth, to its acknowledgement).
#[derive(Default)]
pub struct Turns(PerKey<String, Mutex<()>>);

impl Turns {
    pub fn of(&self, id: &str) -> Arc<Mutex<()>> {
        self.0.of(id.to_owned(), Mutex::default)
    }
}

/// `m`'s lock, or None when whoever has it still does at `until` (tried at least once).
pub fn lock_by<T>(m: &Mutex<T>, until: Instant) -> Option<MutexGuard<'_, T>> {
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= until => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Status = Status {
        on: true,
        brightness: 80,
        hue: Some(Hue::Color(0, 0, 255)),
    };
    const OFF: Status = Status { on: false, ..ON };

    fn t0() -> Instant {
        Instant::now()
    }

    fn after(plan_of: Option<Plan>) -> Plan {
        plan_of.expect("a Govee tap")
    }

    #[test]
    fn a_turn_is_waited_for_until_the_deadline_and_is_per_light() {
        let turns = Turns::default();
        let (a, b) = (turns.of("a"), turns.of("b"));
        let held = a.lock().unwrap();
        let again = turns.of("a");
        assert!(lock_by(&again, t0() + Duration::from_millis(30)).is_none());
        assert!(lock_by(&b, t0()).is_some(), "another light's is free");
        drop(held);
        assert!(lock_by(&again, t0()).is_some());
    }

    #[test]
    fn a_toggle_goes_the_other_way_from_what_is_believed() {
        assert_eq!(
            after(plan(Some(ON), Some(Tap::Toggle))).cmds,
            [Cmd::Power(false)]
        );
        assert_eq!(
            after(plan(Some(OFF), Some(Tap::Toggle))).cmds,
            [Cmd::Power(true)]
        );
        assert_eq!(
            after(plan(None, Some(Tap::Toggle))).cmds,
            [Cmd::Power(true)],
            "never heard: off"
        );
    }

    /// Two taps before a reading arrives: the second starts from what the first asked.
    #[test]
    fn two_quick_toggles_go_on_then_off() {
        let now = t0();
        let mut light = Light::heard_at(OFF, now);
        let first = after(plan(light.believed(now), Some(Tap::Toggle)));
        assert_eq!(first.cmds, [Cmd::Power(true)]);
        light.asked(first.becomes, now);
        let second = after(plan(light.believed(now), Some(Tap::Toggle)));
        assert_eq!(second.cmds, [Cmd::Power(false)], "not on twice");
        light.asked(second.becomes, now);
        assert_eq!(light.believed(now).map(|s| s.on), Some(false));
    }

    #[test]
    fn a_colour_a_brightness_or_a_scene_wakes_a_light_that_is_not_known_on() {
        let red = Tap::Rgb(255, 0, 0);
        for off in [Some(OFF), None] {
            let p = after(plan(off, Some(red)));
            assert_eq!(
                p.cmds,
                [Cmd::Power(true), Cmd::Colour(Hue::Color(255, 0, 0))]
            );
            assert!(p.becomes.on);
            let p = after(plan(off, Some(Tap::Kelvin(2700))));
            assert_eq!(p.cmds, [Cmd::Power(true), Cmd::Colour(Hue::Kelvin(2700))]);
            let p = after(plan(off, Some(Tap::Bri(30))));
            assert_eq!(p.cmds, [Cmd::Power(true), Cmd::Brightness(30)]);
            assert_eq!(p.becomes.brightness, 30);
            let p = after(plan(off, None));
            assert_eq!(p.cmds, [Cmd::Power(true)]);
            assert!(
                p.scene && p.becomes.hue.is_none(),
                "a scene shows no one colour"
            );
        }
        // a light that is on is not told to turn on again
        assert_eq!(
            after(plan(Some(ON), Some(red))).cmds,
            [Cmd::Colour(Hue::Color(255, 0, 0))]
        );
        assert_eq!(
            after(plan(Some(ON), Some(Tap::Bri(30)))).cmds,
            [Cmd::Brightness(30)]
        );
        assert!(plan(Some(ON), Some(Tap::Run)).is_none());
    }

    /// Off, then a colour before any reading says so: the colour wakes it.
    #[test]
    fn off_then_colour_turns_it_on_first() {
        let now = t0();
        let mut light = Light::heard_at(ON, now);
        let off = after(plan(light.believed(now), Some(Tap::Off)));
        light.asked(off.becomes, now);
        let colour = after(plan(light.believed(now), Some(Tap::Rgb(1, 2, 3))));
        assert_eq!(colour.cmds[0], Cmd::Power(true));
        let bri = {
            let mut light = Light::heard_at(ON, now);
            light.asked(off.becomes, now);
            after(plan(light.believed(now), Some(Tap::Bri(40))))
        };
        assert_eq!(
            bri.cmds,
            [Cmd::Power(true), Cmd::Brightness(40)],
            "off then brightness"
        );
    }

    #[test]
    fn a_reading_that_began_before_a_tap_is_older_than_it() {
        let now = t0();
        let mut light = Light::heard_at(ON, now);
        let asked_before = light.asks(); // a reading is requested here...
        let off = after(plan(light.believed(now), Some(Tap::Off)));
        light.asked(off.becomes, now); // ...a tap comes...
        assert!(
            !light.heard(ON, asked_before, now),
            "...and the reading says 'on'"
        );
        assert_eq!(light.believed(now).map(|s| s.on), Some(false));
        assert_eq!(
            light.reported().map(|(s, _)| s.on),
            Some(true),
            "only what was heard is reported"
        );
        // one requested after the tap is the light's own word
        assert!(light.heard(OFF, light.asks(), now));
        assert_eq!(light.reported().map(|(s, _)| s.on), Some(false));
    }

    /// What was asked is not told to the board as done: only a reading is.
    #[test]
    fn what_was_asked_is_never_reported() {
        let now = t0();
        let mut light = Light::<Status>::default();
        assert!(light.reported().is_none());
        light.asked(ON, now);
        assert!(light.reported().is_none(), "asked, not heard");
        assert_eq!(light.believed(now), Some(ON));
        assert_eq!(
            light.believed(now + ASK_HOLDS + Duration::from_secs(1)),
            None,
            "a lost command is not believed for ever"
        );
    }

    /// A tap just before a flash: the flash puts back what the tap made it, not the old reading.
    #[test]
    fn a_flash_puts_back_what_a_tap_just_before_it_asked() {
        let now = t0();
        let fresh = |at: Instant| now.saturating_duration_since(at) < Duration::from_secs(20);
        let mut light = Light::heard_at(ON, now);
        assert_eq!(light.restorable(now, fresh), Some(ON));
        let off = after(plan(light.believed(now), Some(Tap::Off)));
        light.asked(off.becomes, now);
        assert_eq!(
            light.restorable(now, fresh).map(|s| s.on),
            Some(false),
            "the tap just before the flash is not undone"
        );
        // a light never heard from, or not for too long, is left alone
        assert_eq!(Light::<Status>::default().restorable(now, fresh), None);
        let old = Light::heard_at(ON, now);
        assert_eq!(
            old.restorable(now + Duration::from_secs(60), |_| false),
            None
        );
    }

    /// What the person taps while a flash has the light decides what is put back.
    #[test]
    fn a_borrowed_light_is_put_back_unless_the_person_took_it_over() {
        let rgb = Tap::Rgb(0, 0, 255);
        let bri = Tap::Bri(20);
        for (was_on, taps, back) in [
            (true, &[][..], &[rgb][..]),
            (false, &[], &[rgb, Tap::Off]),
            (true, &[Some(Tap::Off)], &[rgb, Tap::Off]),
            (true, &[Some(Tap::Off), Some(Tap::On)], &[rgb]),
            (true, &[Some(Tap::Rgb(0, 255, 0)), Some(Tap::Off)], &[]),
            (true, &[Some(Tap::Toggle)], &[]),
            (true, &[Some(Tap::Kelvin(2700))], &[]),
            (true, &[None], &[]),
            (true, &[Some(bri)], &[rgb]),
            (false, &[Some(Tap::On)], &[rgb]),
            (false, &[Some(bri)], &[rgb]),
        ] {
            let mut b = Borrow::of(if was_on { ON } else { OFF }).unwrap();
            for t in taps {
                b.tapped(*t);
            }
            assert_eq!(b.put_back(), back, "was on {was_on}, then {taps:?}");
        }
        let white = Status {
            hue: Some(Hue::Kelvin(2700)),
            ..OFF
        };
        assert_eq!(
            Borrow::of(white).unwrap().put_back(),
            [Tap::Kelvin(2700), Tap::Off]
        );
        assert_eq!(
            Borrow::of(Status { hue: None, ..ON }),
            None,
            "a scene can't be put back"
        );
    }

    #[test]
    fn a_confirmed_state_is_heard_and_older_readings_are_dropped() {
        let now = t0();
        let mut light = Light::heard_at(OFF, now);
        let before = light.asks();
        light.confirmed(ON, now);
        assert_eq!(light.reported().map(|(s, _)| s.on), Some(true));
        assert!(!light.heard(OFF, before, now));
    }
}
