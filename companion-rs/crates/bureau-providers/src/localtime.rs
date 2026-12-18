//! Local wall-clock time, from `jiff`: what the Transit hours need (day of the week, minutes after
//! midnight, the month), from a UNIX time and a time zone.
//!
//! The zone is the operating system's, on every OS (`system_zone`: the `TZ` variable, then
//! `/etc/localtime` on macOS and Linux, Windows' own setting mapped to its IANA name), and a
//! test gives an explicit zone instead (`TimeZone::get("America/Toronto")`).
//!
//! Like Python's naive `datetime` arithmetic, the hours of a day are counted on the wall clock:
//! a day with a daylight-saving change is still 24 hours long here. What the zone decides is
//! which wall-clock reading a moment has, daylight saving included: at 06:30 in Toronto on the
//! day the clocks go forward, it is 06:30 whatever the day's length.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

/// The operating system's time zone, looked up when asked (so a change of zone while the
/// companion runs is followed). If the system won't say, jiff's own fallback applies: a zone that
/// behaves like UTC.
pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

/// Seconds since 1970-01-01 00:00 of a civil reading taken as UTC (0 outside jiff's years).
fn naive_secs(dt: DateTime) -> i64 {
    TimeZone::UTC.to_timestamp(dt).map_or(0, |t| t.as_second())
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian); 0 for a date that doesn't exist.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let date = i16::try_from(y)
        .ok()
        .zip(i8::try_from(m).ok().zip(i8::try_from(d).ok()))
        .and_then(|(y, (m, d))| Date::new(y, m, d).ok());
    date.map_or(0, |date| naive_secs(date.at(0, 0, 0, 0)).div_euclid(86_400))
}

/// A moment on the wall clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wall {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    /// 0 = Monday ... 6 = Sunday.
    pub weekday: u32,
    pub minute_of_day: u32,
    /// Seconds from 1970-01-01 00:00 on this wall clock (not UTC).
    pub secs: f64,
    dt: DateTime,
}

impl Wall {
    /// The wall clock of `ts` (UNIX seconds) in `zone`, at that moment's offset.
    pub fn at(ts: f64, zone: &TimeZone) -> Self {
        let offset =
            Timestamp::from_second(ts.floor() as i64).map_or(0, |t| zone.to_offset(t).seconds());
        Self::from_secs(ts + f64::from(offset))
    }

    /// The reading `secs` seconds after 1970-01-01 00:00 on a wall clock (no zone involved).
    pub fn from_secs(secs: f64) -> Self {
        let dt = Timestamp::from_second(secs.floor() as i64)
            .map_or(DateTime::constant(1970, 1, 1, 0, 0, 0, 0), |t| {
                TimeZone::UTC.to_datetime(t)
            });
        Self {
            year: i64::from(dt.year()),
            month: dt.month() as u32,
            day: dt.day() as u32,
            weekday: dt.weekday().to_monday_zero_offset() as u32,
            minute_of_day: dt.hour() as u32 * 60 + dt.minute() as u32,
            secs,
            dt,
        }
    }

    /// "2026-12", the key of a month.
    pub fn month_key(&self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    /// Midnight at the start of the day.
    pub fn day_start(&self) -> f64 {
        naive_secs(self.dt.date().at(0, 0, 0, 0)) as f64
    }

    /// Midnight at the start of the next month.
    pub fn next_month_start(&self) -> f64 {
        let next = self
            .dt
            .date()
            .first_of_month()
            .checked_add(Span::new().months(1))
            .unwrap_or(self.dt.date());
        naive_secs(next.at(0, 0, 0, 0)) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toronto() -> TimeZone {
        TimeZone::get("America/Toronto").expect("the zone database knows Toronto")
    }

    /// UNIX seconds of a UTC civil time.
    fn utc(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> f64 {
        naive_secs(DateTime::constant(y, mo, d, h, mi, 0, 0)) as f64
    }

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(
            days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28),
            2
        );
        assert_eq!(
            days_from_civil(2026, 12, 1) - days_from_civil(2026, 11, 1),
            30
        );
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(days_from_civil(2026, 2, 30), 0, "no such date");
        // `from_secs` is the inverse, across leap days and centuries.
        for days in (-200_000..200_000).step_by(997) {
            let w = Wall::from_secs(days as f64 * 86_400.0 + 3600.0);
            assert_eq!(days_from_civil(w.year, w.month, w.day), days, "{w:?}");
        }
        let leap = Wall::from_secs(days_from_civil(2024, 2, 29) as f64 * 86_400.0);
        assert_eq!((leap.year, leap.month, leap.day), (2024, 2, 29));
    }

    #[test]
    fn the_wall_clock_knows_the_weekday_the_minute_and_the_month() {
        // 2026-11-30 is a Monday (the Python tests rely on it).
        let w = Wall::at(
            days_from_civil(2026, 11, 30) as f64 * 86_400.0 + 7.0 * 3600.0 + 90.0,
            &TimeZone::UTC,
        );
        assert_eq!((w.year, w.month, w.day, w.weekday), (2026, 11, 30, 0));
        assert_eq!(w.minute_of_day, 7 * 60 + 1);
        assert_eq!(w.month_key(), "2026-11");
        assert_eq!(
            w.next_month_start(),
            days_from_civil(2026, 12, 1) as f64 * 86_400.0
        );
        assert_eq!(
            Wall::from_secs(days_from_civil(2026, 12, 31) as f64 * 86_400.0).next_month_start(),
            days_from_civil(2027, 1, 1) as f64 * 86_400.0
        );
        assert_eq!(
            Wall::from_secs(days_from_civil(2024, 2, 10) as f64 * 86_400.0).next_month_start(),
            days_from_civil(2024, 3, 1) as f64 * 86_400.0,
            "February of a leap year"
        );
        assert_eq!(
            w.day_start(),
            days_from_civil(2026, 11, 30) as f64 * 86_400.0
        );
        // The zone moves the wall clock across midnight and the weekday with it.
        let late = days_from_civil(2026, 11, 29) as f64 * 86_400.0 + 23.0 * 3600.0;
        assert_eq!(Wall::at(late, &TimeZone::UTC).weekday, 6);
        let ahead = TimeZone::fixed(jiff::tz::offset(2));
        let behind = TimeZone::fixed(jiff::tz::offset(-5));
        assert_eq!(Wall::at(late, &ahead).weekday, 0);
        assert_eq!(Wall::at(late, &behind).minute_of_day, 18 * 60);
    }

    #[test]
    fn a_fraction_of_a_second_is_kept() {
        let w = Wall::at(utc(2026, 11, 30, 7, 0) + 0.25, &TimeZone::UTC);
        assert_eq!(w.secs, utc(2026, 11, 30, 7, 0) + 0.25);
        assert_eq!(w.minute_of_day, 7 * 60);
    }

    /// Toronto went from EST (UTC-5) to EDT (UTC-4) at 02:00 on 2026-03-08: the clock read 01:59,
    /// then 03:00.
    #[test]
    fn spring_forward_skips_an_hour_of_the_wall_clock() {
        let z = toronto();
        let at = |h, m| Wall::at(utc(2026, 3, 8, h, m), &z);
        // 06:59 UTC is 01:59 EST; one minute later it is 03:00 EDT.
        let before = at(6, 59);
        let after = at(7, 0);
        assert_eq!((before.day, before.minute_of_day), (8, 60 + 59));
        assert_eq!((after.day, after.minute_of_day), (8, 3 * 60));
        assert!(
            at(6, 59).secs + 60.0 < at(7, 0).secs,
            "an hour of readings never happens"
        );
        // Two days earlier and the day after, the offset is the ordinary one.
        let sat = Wall::at(utc(2026, 3, 7, 12, 0), &z);
        let mon = Wall::at(utc(2026, 3, 9, 12, 0), &z);
        assert_eq!(sat.minute_of_day, 7 * 60, "noon UTC is 07:00 EST");
        assert_eq!(mon.minute_of_day, 8 * 60, "noon UTC is 08:00 EDT");
        // The weekday follows the zone: 03:30 UTC Sunday is still Saturday evening in Toronto.
        let night = Wall::at(utc(2026, 3, 8, 3, 30), &z);
        assert_eq!(
            (night.weekday, night.day, night.minute_of_day),
            (5, 7, 22 * 60 + 30)
        );
    }

    /// Toronto went from EDT to EST at 02:00 on 2026-11-01: the clock read 01:59 EDT, then 01:00
    /// EST, so one reading happens twice.
    #[test]
    fn fall_back_repeats_an_hour_of_the_wall_clock() {
        let z = toronto();
        let first = Wall::at(utc(2026, 11, 1, 5, 30), &z); // 01:30 EDT
        let second = Wall::at(utc(2026, 11, 1, 6, 30), &z); // 01:30 EST
        assert_eq!(first.minute_of_day, 60 + 30);
        assert_eq!(
            second.minute_of_day,
            60 + 30,
            "the same reading, an hour later"
        );
        assert_eq!(first.secs, second.secs);
        let later = Wall::at(utc(2026, 11, 1, 7, 30), &z);
        assert_eq!(later.minute_of_day, 2 * 60 + 30);
        // Noon on either side: 12:00 EDT the day before, 12:00 EST the day after.
        assert_eq!(
            Wall::at(utc(2026, 10, 31, 16, 0), &z).minute_of_day,
            12 * 60
        );
        assert_eq!(Wall::at(utc(2026, 11, 2, 17, 0), &z).minute_of_day, 12 * 60);
    }

    #[test]
    fn the_month_and_its_end_follow_the_zone() {
        let z = toronto();
        // 03:00 UTC on the 1st of December is still the evening of 30 November in Toronto.
        let w = Wall::at(utc(2026, 12, 1, 3, 0), &z);
        assert_eq!(w.month_key(), "2026-11");
        assert_eq!(
            w.next_month_start(),
            days_from_civil(2026, 12, 1) as f64 * 86_400.0
        );
        // Summer time: 03:59 UTC on 1 July is 23:59 on 30 June.
        assert_eq!(Wall::at(utc(2026, 7, 1, 3, 59), &z).month_key(), "2026-06");
        assert_eq!(Wall::at(utc(2026, 7, 1, 4, 0), &z).month_key(), "2026-07");
    }

    #[test]
    fn the_system_zone_gives_an_offset_that_is_plausible() {
        let zone = system_zone();
        let offset = |ts: f64| {
            zone.to_offset(Timestamp::from_second(ts as i64).unwrap())
                .seconds()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let here = offset(now);
        assert!((-14 * 3600..=14 * 3600).contains(&here), "{here}");
        assert_eq!(
            here % 900,
            0,
            "a zone's offset is a multiple of fifteen minutes"
        );
        // Summer and winter of the same year differ by 0 or one hour.
        let (jan, jul) = (offset(1_768_000_000.0), offset(1_784_000_000.0));
        assert!((jan - jul).abs() <= 3600, "{jan} {jul}");
    }
}
