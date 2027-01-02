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

    /// Unix milliseconds for a local civil date and time in this zone. A time the clocks skip is
    /// the moment they have skipped it; one that comes twice is the earlier.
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
    let (before, after) = (offset_at(utc - DAY), offset_at(utc + DAY));
    let by_old = utc - i64::from(before) * 60_000;
    if offset_at(by_old) == before {
        return by_old;
    }
    let by_new = utc - i64::from(after) * 60_000;
    if offset_at(by_new) == after {
        return by_new;
    }
    // Skipped: the clocks change between the two, on a whole minute.
    let (mut old, mut new) = (by_new, by_old);
    while new - old > 60_000 {
        let middle = old + (new - old) / 120_000 * 60_000;
        if offset_at(middle) == before {
            old = middle;
        } else {
            new = middle;
        }
    }
    new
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
    fn a_time_the_clocks_skip_is_when_they_have_skipped_it_and_one_that_comes_twice_is_the_first() {
        let utc = |month, day, hour, minute| Fixed(0).ms(2027, month, day, hour, minute);
        // New York, then Berlin: the change, in minutes from UTC before and after it, and a time
        // on that day with the moment it stands for.
        for (change, before, after, (day, hour, minute), moment) in [
            (utc(3, 14, 7, 0), -300, -240, (14, 2, 30), utc(3, 14, 7, 0)),
            (utc(3, 14, 7, 0), -300, -240, (14, 1, 59), utc(3, 14, 6, 59)),
            (utc(3, 14, 7, 0), -300, -240, (14, 3, 0), utc(3, 14, 7, 0)),
            (utc(3, 28, 1, 0), 60, 120, (28, 2, 30), utc(3, 28, 1, 0)),
            (utc(3, 28, 1, 0), 60, 120, (28, 9, 0), utc(3, 28, 7, 0)),
        ] {
            let at = |t: i64| if t < change { before } else { after };
            assert_eq!(local_ms_with(2027, 3, day, hour, minute, at), moment);
        }
        // New York goes back from 2:00 to 1:00.
        let change = utc(11, 7, 6, 0);
        let at = |t: i64| if t < change { -240 } else { -300 };
        assert_eq!(local_ms_with(2027, 11, 7, 1, 30, at), utc(11, 7, 5, 30));
        assert_eq!(local_ms_with(2027, 11, 7, 2, 0, at), utc(11, 7, 7, 0));
    }
}
