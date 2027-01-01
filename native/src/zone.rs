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
