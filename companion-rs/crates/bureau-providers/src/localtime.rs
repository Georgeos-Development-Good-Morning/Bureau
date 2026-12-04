//! Local wall-clock time without a calendar crate: what the Transit hours need (day of the week,
//! minutes after midnight, the month), from a UNIX time and the zone's offset at that moment.
//!
//! Like Python's naive `datetime` arithmetic, the hours of a day are counted on the wall clock:
//! a day with a daylight-saving change is still 24 hours long here.

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count (the inverse of `days_from_civil`).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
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
}

impl Wall {
    /// The wall clock of `ts` (UNIX seconds) in a zone `offset` seconds ahead of UTC.
    pub fn at(ts: f64, offset: i64) -> Self {
        Self::from_secs(ts + offset as f64)
    }

    pub fn from_secs(secs: f64) -> Self {
        let days = (secs / 86_400.0).floor() as i64;
        let (year, month, day) = civil_from_days(days);
        let into_day = secs - days as f64 * 86_400.0;
        Self {
            year,
            month,
            day,
            // 1970-01-01 was a Thursday.
            weekday: (days + 3).rem_euclid(7) as u32,
            minute_of_day: (into_day / 60.0).floor() as u32,
            secs,
        }
    }

    /// "2026-12", the key of a month.
    pub fn month_key(&self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    /// Midnight at the start of the day.
    pub fn day_start(&self) -> f64 {
        (self.secs / 86_400.0).floor() * 86_400.0
    }

    /// Midnight at the start of the next month.
    pub fn next_month_start(&self) -> f64 {
        let (y, m) = if self.month == 12 {
            (self.year + 1, 1)
        } else {
            (self.year, self.month + 1)
        };
        days_from_civil(y, m, 1) as f64 * 86_400.0
    }
}

/// Seconds the local time is ahead of UTC at `ts`, from the operating system's zone.
#[cfg(windows)]
pub fn system_utc_offset(ts: f64) -> i64 {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    // 100 ns ticks since 1601-01-01; 1970-01-01 is 11,644,473,600 s after that.
    let whole = ts.floor();
    let ticks = ((whole + 11_644_473_600.0).max(0.0) as u64).saturating_mul(10_000_000);
    let file = FILETIME {
        dwLowDateTime: (ticks & 0xffff_ffff) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: both calls read the first argument and write the last, which are live locals.
    let converted = unsafe {
        FileTimeToSystemTime(&file, &mut utc)
            .and_then(|()| SystemTimeToTzSpecificLocalTime(None, &utc, &mut local))
    };
    if converted.is_err() {
        return 0;
    }
    let as_secs = |t: &SYSTEMTIME| {
        days_from_civil(i64::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay)) * 86_400
            + i64::from(t.wHour) * 3600
            + i64::from(t.wMinute) * 60
            + i64::from(t.wSecond)
    };
    as_secs(&local) - as_secs(&utc)
}

/// Where no zone lookup is written yet (macOS and Linux: M2/M3), local time is UTC.
#[cfg(not(windows))]
pub fn system_utc_offset(_ts: f64) -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip_and_match_known_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        for z in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn the_wall_clock_knows_the_weekday_the_minute_and_the_month() {
        // 2026-11-30 is a Monday (the Python tests rely on it).
        let w = Wall::at(
            days_from_civil(2026, 11, 30) as f64 * 86_400.0 + 7.0 * 3600.0 + 90.0,
            0,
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
        // The zone moves the wall clock across midnight and the weekday with it.
        let late = days_from_civil(2026, 11, 29) as f64 * 86_400.0 + 23.0 * 3600.0;
        assert_eq!(Wall::at(late, 0).weekday, 6);
        assert_eq!(Wall::at(late, 2 * 3600).weekday, 0);
        assert_eq!(Wall::at(late, -5 * 3600).minute_of_day, 18 * 60);
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_zone_offset_is_a_plausible_one() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let offset = system_utc_offset(now);
        assert!((-14 * 3600..=14 * 3600).contains(&offset), "{offset}");
        // A zone's offset is a multiple of fifteen minutes.
        assert_eq!(offset % 900, 0, "{offset}");
        // Summer and winter of the same year differ by 0 or one hour.
        let jan = system_utc_offset(1_768_000_000.0);
        let jul = system_utc_offset(1_784_000_000.0);
        assert!((jan - jul).abs() <= 3600, "{jan} {jul}");
    }
}
