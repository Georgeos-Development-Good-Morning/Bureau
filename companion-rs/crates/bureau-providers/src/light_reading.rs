//! What a light says of itself, typed: what every kind's `describe` returns, what a group's
//! members come to, and the one place either becomes the keys of a `lights` entry (PROTOCOL.md).
//! Pure: no sockets, no clock.

use std::time::{Duration, Instant};

use bureau_core::board_slots::{COLOR_TOLERANCE, KELVIN_TOLERANCE};
use bureau_core::lights::{KELVIN_MAX, KELVIN_MIN};
use serde_json::{Map, Value, json};

use crate::govee::{Hue, Status};

/// Why a light's state isn't known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Searching,
    Unreachable,
}

impl Link {
    /// The word for it, in the message and on the Status page.
    pub fn word(self) -> &'static str {
        match self {
            Link::Searching => "searching",
            Link::Unreachable => "unreachable",
        }
    }
}

/// The state of a light, or of a group of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reading {
    /// Some: it reports a state.
    pub on: Option<bool>,
    /// With `on` None: why. None with `on` None: it can't report one.
    pub link: Option<Link>,
    /// 0-100, as the light says it.
    pub brightness: Option<u8>,
    pub hue: Option<Hue>,
    pub can_color: bool,
}

/// A scene as the board offers it: `<light>:scene:<id>` starts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneChoice {
    pub id: String,
    pub name: String,
}

/// What a `LightKind` says about one light, on top of its id and name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Description {
    pub reading: Reading,
    /// How it is reached, when the board should say so ("bluetooth").
    pub via: Option<&'static str>,
    pub scenes: Vec<SceneChoice>,
}

/// How long a kind takes a light at its last word, and how long it looks for one that has never
/// answered before saying it can't be reached. The rule is the same for every kind; only these
/// two differ, with how often it asks.
#[derive(Debug, Clone, Copy)]
pub struct Freshness {
    pub stale: Duration,
    pub search: Duration,
}

impl Freshness {
    /// Whether what a light said at `at` still counts.
    pub fn is_fresh(&self, at: Instant, now: Instant) -> bool {
        now.saturating_duration_since(at) < self.stale
    }

    /// `known`: the light's last word and when. `started_at`: when the kind began asking (None:
    /// it hasn't yet). A state that went stale is unreachable, not searched for, and is never
    /// shown as off.
    pub fn reading(
        &self,
        known: Option<(Status, Instant)>,
        started_at: Option<Instant>,
        now: Instant,
    ) -> Reading {
        match known {
            Some((status, at)) if self.is_fresh(at, now) => Reading {
                on: Some(status.on),
                brightness: Some(status.brightness),
                hue: status.hue,
                ..Reading::default()
            },
            Some(_) => Reading::away(Link::Unreachable),
            None => {
                let looking =
                    started_at.is_none_or(|t| now.saturating_duration_since(t) < self.search);
                Reading::away(if looking {
                    Link::Searching
                } else {
                    Link::Unreachable
                })
            }
        }
    }
}

impl Reading {
    pub fn away(link: Link) -> Self {
        Self {
            link: Some(link),
            ..Self::default()
        }
    }

    /// A light that answers with a state.
    fn reachable(&self) -> bool {
        self.on.is_some()
    }

    fn lit(&self) -> bool {
        self.on == Some(true)
    }
}

impl Description {
    /// The light's keys of its `lights` entry, after `id`, `name` and `kind`.
    pub fn write_into(&self, item: &mut Map<String, Value>) {
        write(&self.reading, Some((self.via, &self.scenes)), None, item);
    }
}

/// What a group of lights is, from what its members report (PROTOCOL.md `lights`, Groups).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupState {
    /// With `on` and `link` both None a member can't report a state, so nothing can be said.
    pub reading: Reading,
    pub count: u8,
    /// Members on.
    pub members_on: u8,
    /// Members that don't answer.
    pub missing: u8,
}

impl GroupState {
    /// The group's keys of its `lights` entry, after `id`, `name` and `kind`. Never `scenes` or
    /// `via`: those belong to one light.
    pub fn write_into(&self, item: &mut Map<String, Value>) {
        write(&self.reading, None, Some(self), item);
    }
}

/// The one writer of a reading. A light says what it can do before its state, a group after:
/// the order the board has always been sent.
fn write(
    r: &Reading,
    light: Option<(Option<&'static str>, &[SceneChoice])>,
    group: Option<&GroupState>,
    item: &mut Map<String, Value>,
) {
    let abilities = |item: &mut Map<String, Value>| {
        // Always: the companion switches each light its own way.
        item.insert("can_on_off".into(), true.into());
        if r.can_color {
            item.insert("can_color".into(), true.into());
        }
    };
    item.insert("on".into(), r.on.map_or(Value::Null, Value::Bool));
    if let Some((via, _)) = light {
        abilities(item);
        if let Some(via) = via {
            item.insert("via".into(), via.into());
        }
    }
    if let Some(link) = r.link {
        item.insert("link".into(), link.word().into());
    }
    if let Some(b) = r.brightness {
        item.insert("brightness".into(), b.into());
    }
    if group.is_some() {
        abilities(item);
    }
    match r.hue {
        Some(Hue::Color(r, g, b)) => {
            item.insert("color".into(), format!("#{r:02X}{g:02X}{b:02X}").into());
        }
        Some(Hue::Kelvin(k)) => {
            item.insert("kelvin".into(), white(k).into());
        }
        None => {}
    }
    if let Some((_, scenes)) = light.filter(|(_, scenes)| !scenes.is_empty()) {
        let list: Vec<Value> = scenes
            .iter()
            .map(|s| json!({"id": s.id, "name": s.name}))
            .collect();
        item.insert("scenes".into(), list.into());
    }
    if let Some(g) = group {
        item.insert(
            "group".into(),
            json!({"count": g.count, "on": g.members_on, "missing": g.missing}),
        );
    }
}

/// A white as the board takes it.
fn white(kelvin: u16) -> u16 {
    kelvin.clamp(KELVIN_MIN, KELVIN_MAX)
}

/// Whether two lights show what a person would call the same colour or white.
fn same_hue(a: Hue, b: Hue) -> bool {
    let close = |a: u8, b: u8| a.abs_diff(b) <= COLOR_TOLERANCE;
    match (a, b) {
        (Hue::Color(r, g, b), Hue::Color(r2, g2, b2)) => {
            close(r, r2) && close(g, g2) && close(b, b2)
        }
        (Hue::Kelvin(k), Hue::Kelvin(k2)) => white(k).abs_diff(white(k2)) <= KELVIN_TOLERANCE,
        _ => false,
    }
}

/// Derives a group from its members (1 to 8 of them), row by row as PROTOCOL.md lists them.
pub fn group_state(members: &[Reading]) -> GroupState {
    let lit: Vec<&Reading> = members.iter().filter(|m| m.lit()).collect();
    // `on`, and `link` when no member answers.
    let (on, link) = if members.iter().any(|m| !m.reachable() && m.link.is_none()) {
        (None, None) // a member can't report a state: nothing can be said
    } else if !members.iter().any(Reading::reachable) {
        let all_searching =
            !members.is_empty() && members.iter().all(|m| m.link == Some(Link::Searching));
        (
            None,
            Some(if all_searching {
                Link::Searching
            } else {
                Link::Unreachable
            }),
        )
    } else {
        // every reachable member on: true; all off: false; mixed: true (group.on tells)
        (Some(!lit.is_empty()), None)
    };
    let lit_brightness: Vec<u32> = lit
        .iter()
        .filter_map(|m| m.brightness)
        .map(|b| u32::from(b.clamp(1, 100)))
        .collect();
    let brightness = (!lit_brightness.is_empty()).then(|| {
        let sum: u32 = lit_brightness.iter().sum();
        let n = lit_brightness.len() as u32;
        ((sum + n / 2) / n).clamp(1, 100) as u8
    });
    GroupState {
        reading: Reading {
            on,
            link,
            brightness,
            // a colour or a white: only when every lit member shows the same one
            hue: lit
                .first()
                .and_then(|first| first.hue)
                .filter(|h| lit.iter().all(|m| m.hue.is_some_and(|x| same_hue(x, *h)))),
            can_color: !members.is_empty() && members.iter().all(|m| m.can_color),
        },
        count: members.len().min(usize::from(u8::MAX)) as u8,
        members_on: lit.len() as u8,
        missing: members
            .iter()
            .filter(|m| !m.reachable() && m.link.is_some())
            .count() as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule both Govee kinds go by, at its edges (each kind's own times are its own tests').
    #[test]
    fn a_light_is_known_while_fresh_searched_for_at_first_and_unreachable_after() {
        let rule = Freshness {
            stale: Duration::from_secs(20),
            search: Duration::from_secs(10),
        };
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let status = Status {
            on: false,
            brightness: 0,
            hue: None,
        };
        let known = Some((status, t0));
        let r = rule.reading(known, Some(t0), at(19));
        assert_eq!((r.on, r.brightness, r.link), (Some(false), Some(0), None));
        for (known, started, now, link) in [
            (known, Some(t0), at(20), Link::Unreachable),
            // it answered once: not looked for as a new one, even right after a start
            (known, Some(at(30)), at(31), Link::Unreachable),
            (None, None, at(99), Link::Searching),
            (None, Some(t0), at(9), Link::Searching),
            (None, Some(t0), at(10), Link::Unreachable),
        ] {
            assert_eq!(rule.reading(known, started, now), Reading::away(link));
        }
        assert!(rule.is_fresh(at(5), t0), "a clock that stands still");
    }

    // ---- group_state: one test per derivation row ----------------------------------------

    fn lit(bri: u8) -> Reading {
        Reading {
            on: Some(true),
            brightness: Some(bri),
            can_color: true,
            ..Reading::default()
        }
    }
    fn dark() -> Reading {
        Reading {
            on: Some(false),
            brightness: Some(50),
            can_color: true,
            ..Reading::default()
        }
    }
    fn away() -> Reading {
        Reading {
            link: Some(Link::Unreachable),
            can_color: true,
            ..Reading::default()
        }
    }
    fn searching() -> Reading {
        Reading {
            link: Some(Link::Searching),
            can_color: true,
            ..Reading::default()
        }
    }
    fn red(r: u8, mut m: Reading) -> Reading {
        m.hue = Some(Hue::Color(r, 0, 0));
        m
    }
    fn white(k: u16, mut m: Reading) -> Reading {
        m.hue = Some(Hue::Kelvin(k));
        m
    }

    #[test]
    fn row_every_reachable_member_on() {
        let g = group_state(&[lit(40), lit(60)]);
        assert_eq!((g.reading.on, g.reading.link), (Some(true), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 2, 0));
    }

    #[test]
    fn row_every_reachable_member_off() {
        let g = group_state(&[dark(), dark()]);
        assert_eq!((g.reading.on, g.reading.link), (Some(false), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 0, 0));
    }

    #[test]
    fn row_mixed_is_on_with_fewer_members_on_than_reachable() {
        let g = group_state(&[lit(40), dark()]);
        assert_eq!(g.reading.on, Some(true));
        assert_eq!((g.count, g.members_on, g.missing), (2, 1, 0));
        assert!(g.members_on < g.count - g.missing);
    }

    #[test]
    fn row_a_member_not_answering_is_counted_and_left_out_of_on() {
        let g = group_state(&[lit(40), away()]);
        assert_eq!((g.reading.on, g.reading.link), (Some(true), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 1, 1));
        assert_eq!(
            g.members_on,
            g.count - g.missing,
            "settled for an on request"
        );
        let g = group_state(&[dark(), away(), searching()]);
        assert_eq!((g.reading.on, g.missing), (Some(false), 2));
    }

    #[test]
    fn row_no_member_answering_is_unknown_and_unreachable() {
        let g = group_state(&[away(), away()]);
        assert_eq!(
            (g.reading.on, g.reading.link),
            (None, Some(Link::Unreachable))
        );
        assert_eq!((g.count, g.members_on, g.missing), (2, 0, 2));
    }

    #[test]
    fn row_searching_only_while_every_member_still_is() {
        assert_eq!(
            group_state(&[searching(), searching()]).reading.link,
            Some(Link::Searching)
        );
        assert_eq!(
            group_state(&[searching(), away()]).reading.link,
            Some(Link::Unreachable)
        );
    }

    #[test]
    fn row_a_member_that_cannot_report_leaves_on_unknown_without_a_link() {
        let apple = Reading::default();
        for members in [[lit(40), apple], [away(), apple], [apple, apple]] {
            let g = group_state(&members);
            assert_eq!((g.reading.on, g.reading.link), (None, None), "{members:?}");
        }
        assert_eq!(group_state(&[lit(40), Reading::default()]).members_on, 1);
    }

    #[test]
    fn row_brightness_is_the_average_of_the_lit_members_that_report_one() {
        assert_eq!(
            group_state(&[lit(40), lit(61)]).reading.brightness,
            Some(51),
            "rounded"
        );
        // an off member, one that doesn't answer, and a lit one without a value are left out
        let no_bri = Reading {
            on: Some(true),
            ..Reading::default()
        };
        assert_eq!(
            group_state(&[lit(30), dark(), away(), no_bri])
                .reading
                .brightness,
            Some(30)
        );
        assert_eq!(group_state(&[dark(), dark()]).reading.brightness, None);
        assert_eq!(group_state(&[no_bri, no_bri]).reading.brightness, None);
    }

    #[test]
    fn row_a_group_takes_colours_only_when_every_member_does() {
        assert!(group_state(&[lit(1), dark(), away()]).reading.can_color);
        let plain = Reading {
            can_color: false,
            ..lit(1)
        };
        assert!(!group_state(&[lit(1), plain]).reading.can_color);
    }

    #[test]
    fn row_colour_only_when_every_lit_member_agrees_within_the_tolerance() {
        let g = group_state(&[red(200, lit(1)), red(200 - COLOR_TOLERANCE, lit(1))]);
        assert_eq!(g.reading.hue, Some(Hue::Color(200, 0, 0)));
        let g = group_state(&[red(200, lit(1)), red(200 - COLOR_TOLERANCE - 1, lit(1))]);
        assert_eq!(g.reading.hue, None, "one step past the tolerance");
        // members that are off or not answering don't vote
        let g = group_state(&[red(200, lit(1)), red(10, dark()), away()]);
        assert_eq!(g.reading.hue, Some(Hue::Color(200, 0, 0)));
        // a lit member with no colour known: unknown, never black
        assert_eq!(group_state(&[red(200, lit(1)), lit(1)]).reading.hue, None);
        // nobody lit: nothing to agree on
        assert_eq!(group_state(&[red(200, dark()), dark()]).reading.hue, None);
    }

    #[test]
    fn row_white_only_when_every_lit_member_agrees_within_the_tolerance() {
        let g = group_state(&[white(2700, lit(1)), white(2700 + KELVIN_TOLERANCE, lit(1))]);
        assert_eq!(g.reading.hue, Some(Hue::Kelvin(2700)));
        let g = group_state(&[
            white(2700, lit(1)),
            white(2700 + KELVIN_TOLERANCE + 1, lit(1)),
        ]);
        assert_eq!(g.reading.hue, None);
        // a colour and a white together agree on neither
        let g = group_state(&[white(2700, lit(1)), red(200, lit(1))]);
        assert_eq!(g.reading.hue, None);
    }
}
