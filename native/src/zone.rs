//! The person's time zone, for `times`: what time it was where they are at a given moment, with
//! the clocks' changes of the year taken into account.

use crate::times::{Calendar, Fixed};

const DAY: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The system's time zone.
    Local,
    /// A zone a fixed number of minutes from UTC all year, for a picture or a test.
    Fixed(i32),
}

impl Zone {
    /// The zone's offset from UTC at `ms`, in minutes.
    fn offset(self, ms: i64) -> i32 {
        match self {
            Zone::Fixed(minutes) => minutes,
            Zone::Local => {
                let seconds = ms.div_euclid(1000) as libc::time_t;
                // SAFETY: `libc::tm` is plain data, for which all zeroes is a valid value.
                let mut tm: libc::tm = unsafe { std::mem::zeroed() };
                // SAFETY: both pointers are valid for the call, and `localtime_r` writes only
                // into `tm`.
                let filled = unsafe { libc::localtime_r(&seconds, &mut tm) };
                if filled.is_null() {
                    0
                } else {
                    (tm.tm_gmtoff / 60) as i32
                }
            }
        }
    }

    /// The calendar for the moment `ms`: fixed at the offset the zone has then.
    fn at(self, ms: i64) -> Fixed {
        Fixed(self.offset(ms))
    }

    /// Local minutes since midnight (`0..1440`) at `ms` in this zone.
    pub fn minutes(self, ms: i64) -> u16 {
        minutes_with(ms, |t| self.offset(t))
    }

    /// Local calendar date of `ms` as `YYYY-MM-DD` in this zone.
    pub fn iso_date(self, ms: i64) -> String {
        self.at(ms).iso_date(ms)
    }

    /// Unix milliseconds for a local civil date and time in this zone.
    pub fn local_ms(self, year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        local_ms_with(year, month, day, hour, minute, |t| self.offset(t))
    }
}

fn local_ms_with(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    offset_at: impl Fn(i64) -> i32,
) -> i64 {
    let utc = Fixed(0).ms(year, month, day, hour, minute);
    let guess = utc - i64::from(offset_at(utc)) * 60_000;
    utc - i64::from(offset_at(guess)) * 60_000
}

/// Local minutes since midnight (`0..1440`) at `ms` given the zone's UTC offset in minutes at `ms`.
fn minutes_with(ms: i64, offset_at: impl Fn(i64) -> i32) -> u16 {
    let offset = i64::from(offset_at(ms)) * 60_000;
    ((ms + offset).rem_euclid(DAY) / 60_000) as u16
}

/// The first moment of the calendar day that `ms` falls in, given a function returning the zone's
/// UTC offset in minutes at any moment.
fn midnight_with(ms: i64, offset_at: impl Fn(i64) -> i32) -> i64 {
    let offset = i64::from(offset_at(ms)) * 60_000;
    let civil_midnight = (ms + offset).div_euclid(DAY) * DAY;
    let start = civil_midnight - offset;
    // The clocks may have changed during the day: the day starts at the offset it has then.
    let then = i64::from(offset_at(start)) * 60_000;
    civil_midnight - then
}

impl Calendar for Zone {
    fn midnight(&self, ms: i64) -> i64 {
        midnight_with(ms, |t| self.offset(t))
    }

    fn year(&self, ms: i64) -> i32 {
        self.at(ms).year(ms)
    }

    fn hour(&self, ms: i64) -> u32 {
        self.at(ms).hour(ms)
    }

    fn clock(&self, ms: i64) -> String {
        self.at(ms).clock(ms)
    }

    fn weekday(&self, ms: i64) -> String {
        self.at(ms).weekday(ms)
    }

    fn date(&self, ms: i64, with_year: bool) -> String {
        self.at(ms).date(ms, with_year)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_zone_reads_the_clock_of_its_offset() {
        let zone = Zone::Fixed(-90);
        let ms = Fixed(0).ms(2025, 3, 1, 10, 30);
        assert_eq!(zone.clock(ms), "09:00");
        assert_eq!(zone.midnight(ms), Fixed(-90).ms(2025, 3, 1, 0, 0));
    }

    #[test]
    fn a_fixed_zone_says_the_hour_of_its_offset() {
        let ms = Fixed(0).ms(2025, 3, 1, 23, 30);
        assert_eq!(Zone::Fixed(0).hour(ms), 23);
        assert_eq!(Zone::Fixed(60).hour(ms), 0);
        assert_eq!(Zone::Fixed(-90).hour(ms), 22);
    }

    #[test]
    fn a_fixed_zone_reports_local_minutes_since_midnight() {
        let ms = Fixed(0).ms(2026, 11, 30, 21, 45);
        assert_eq!(Zone::Fixed(0).minutes(ms), 21 * 60 + 45);
        assert_eq!(Zone::Fixed(60).minutes(ms), 22 * 60 + 45);
        assert_eq!(Zone::Fixed(-90).minutes(ms), 20 * 60 + 15);
        assert_eq!(Zone::Fixed(0).minutes(Fixed(0).ms(2026, 11, 30, 0, 0)), 0);
        assert_eq!(
            Zone::Fixed(0).minutes(Fixed(0).ms(2026, 11, 30, 23, 59)),
            23 * 60 + 59
        );
    }

    #[test]
    fn the_system_zone_has_a_midnight_before_the_moment_and_within_a_day() {
        let ms = Fixed(0).ms(2025, 7, 1, 12, 0);
        let midnight = Zone::Local.midnight(ms);
        assert!(midnight <= ms && ms - midnight <= DAY + 3_600_000);
        assert_eq!(Zone::Local.midnight(midnight), midnight);
    }

    #[test]
    fn midnight_on_dst_fall_back_day_returns_local_start_of_day() {
        // Europe/Berlin fall-back on 2025-10-26: 03:00 CEST (+120) -> 02:00 CET (+60) at 01:00 UTC.
        let transition = Fixed(0).ms(2025, 10, 26, 1, 0);
        let off = |t: i64| if t < transition { 120 } else { 60 };
        let expected = Fixed(120).ms(2025, 10, 26, 0, 0);

        for ms in [
            Fixed(120).ms(2025, 10, 26, 0, 30),
            Fixed(60).ms(2025, 10, 26, 2, 30),
            Fixed(60).ms(2025, 10, 26, 23, 30),
        ] {
            let m = midnight_with(ms, off);
            assert_eq!(m, expected);
            assert!(m <= ms);
            assert_eq!(midnight_with(m, off), m);
        }
    }

    #[test]
    fn midnight_on_dst_spring_forward_day_returns_local_start_of_day() {
        // Europe/Berlin spring-forward on 2025-03-30: 02:00 CET (+60) -> 03:00 CEST (+120) at 01:00 UTC.
        let transition = Fixed(0).ms(2025, 3, 30, 1, 0);
        let off = |t: i64| if t < transition { 60 } else { 120 };
        let expected = Fixed(60).ms(2025, 3, 30, 0, 0);

        for ms in [
            Fixed(60).ms(2025, 3, 30, 0, 30),
            Fixed(120).ms(2025, 3, 30, 3, 30),
            Fixed(120).ms(2025, 3, 30, 23, 30),
        ] {
            let m = midnight_with(ms, off);
            assert_eq!(m, expected);
            assert!(m <= ms);
            assert_eq!(midnight_with(m, off), m);
        }
    }

    #[test]
    fn minutes_on_dst_fall_back_day_tracks_wall_clock_without_60m_drift() {
        // Europe/Berlin fall-back on 2025-10-26: 03:00 CEST (+120) -> 02:00 CET (+60) at 01:00 UTC.
        let transition = Fixed(0).ms(2025, 10, 26, 1, 0);
        let off = |t: i64| if t < transition { 120 } else { 60 };

        assert_eq!(minutes_with(Fixed(120).ms(2025, 10, 26, 0, 30), off), 30);
        assert_eq!(
            minutes_with(Fixed(60).ms(2025, 10, 26, 2, 30), off),
            2 * 60 + 30
        );
        assert_eq!(
            minutes_with(Fixed(60).ms(2025, 10, 26, 21, 59), off),
            21 * 60 + 59
        );
        assert_eq!(
            minutes_with(Fixed(60).ms(2025, 10, 26, 22, 0), off),
            22 * 60
        );
        assert_eq!(
            minutes_with(Fixed(60).ms(2025, 10, 26, 23, 30), off),
            23 * 60 + 30
        );
    }

    #[test]
    fn minutes_on_dst_spring_forward_day_tracks_wall_clock_without_60m_drift() {
        // Europe/Berlin spring-forward on 2025-03-30: 02:00 CET (+60) -> 03:00 CEST (+120) at 01:00 UTC.
        let transition = Fixed(0).ms(2025, 3, 30, 1, 0);
        let off = |t: i64| if t < transition { 60 } else { 120 };

        assert_eq!(minutes_with(Fixed(60).ms(2025, 3, 30, 0, 30), off), 30);
        assert_eq!(
            minutes_with(Fixed(120).ms(2025, 3, 30, 3, 30), off),
            3 * 60 + 30
        );
        assert_eq!(
            minutes_with(Fixed(120).ms(2025, 3, 30, 21, 59), off),
            21 * 60 + 59
        );
        assert_eq!(
            minutes_with(Fixed(120).ms(2025, 3, 30, 22, 0), off),
            22 * 60
        );
        assert_eq!(
            minutes_with(Fixed(120).ms(2025, 3, 30, 23, 30), off),
            23 * 60 + 30
        );
    }

    #[test]
    fn local_ms_and_iso_date_round_trip_for_fixed_zones() {
        let zone = Zone::Fixed(-300);
        let ms = zone.local_ms(2026, 12, 1, 14, 30);
        assert_eq!(ms, Fixed(-300).ms(2026, 12, 1, 14, 30));
        assert_eq!(zone.iso_date(ms), "2026-12-01");
        assert_eq!(zone.clock(ms), "14:30");
    }
}
