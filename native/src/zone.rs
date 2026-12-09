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
}

impl Calendar for Zone {
    fn midnight(&self, ms: i64) -> i64 {
        let offset = i64::from(self.offset(ms)) * 60_000;
        let start = (ms + offset).div_euclid(DAY) * DAY - offset;
        // The clocks may have changed during the day: the day starts at the offset it has then.
        let then = i64::from(self.offset(start)) * 60_000;
        (ms + then).div_euclid(DAY) * DAY - then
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
    fn the_system_zone_has_a_midnight_before_the_moment_and_within_a_day() {
        let ms = Fixed(0).ms(2025, 7, 1, 12, 0);
        let midnight = Zone::Local.midnight(ms);
        assert!(midnight <= ms && ms - midnight <= DAY + 3_600_000);
        assert_eq!(Zone::Local.midnight(midnight), midnight);
    }
}
