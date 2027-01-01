//! Times said in the person's words. Everything that depends on the clock, the time zone or the locale
//! is a parameter: the moment is passed in, and a `Calendar` says how the person's zone and locale write it.

const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

/// How the person's time zone and locale read and write a moment (Unix milliseconds).
pub trait Calendar {
    /// The first moment of the calendar day that `ms` falls in.
    fn midnight(&self, ms: i64) -> i64;
    /// The calendar year that `ms` falls in.
    fn year(&self, ms: i64) -> i32;
    /// The hour of the day, 0 to 23, whatever clock the locale writes.
    fn hour(&self, ms: i64) -> u32;
    /// The time of day, short, as the locale writes it: "09:05" or "9:05 AM".
    fn clock(&self, ms: i64) -> String;
    /// The weekday, short: "Fri".
    fn weekday(&self, ms: i64) -> String;
    /// The date, short: "12 Nov"; the year too when `with_year`.
    fn date(&self, ms: i64, with_year: bool) -> String;
}

/// A calendar a fixed number of minutes from UTC, with English names and a 24-hour clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed(pub i32);

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The days since 1970-01-01 of a date in the proleptic Gregorian calendar (`month` 1 to 12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year, month (1 to 12) and day of the day number `days` since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

impl Fixed {
    fn offset(&self) -> i64 {
        i64::from(self.0) * MINUTE
    }

    /// The day number since 1970-01-01 of the local day that `ms` falls in.
    fn days(&self, ms: i64) -> i64 {
        (ms + self.offset()).div_euclid(DAY)
    }

    /// The moment of a local date and time (`month` 1 to 12).
    pub fn ms(&self, year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        days_from_civil(i64::from(year), i64::from(month), i64::from(day)) * DAY
            + (i64::from(hour) * 60 + i64::from(minute)) * MINUTE
            - self.offset()
    }

    /// The local calendar date of `ms` as `YYYY-MM-DD`.
    pub fn iso_date(&self, ms: i64) -> String {
        let (year, month, day) = civil_from_days(self.days(ms));
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// The weekday of a date, counted from Monday as 0.
pub fn weekday_from_monday(date: (i32, u32, u32)) -> usize {
    let (year, month, day) = date;
    // 1970-01-01 was a Thursday.
    (days_from_civil(year.into(), month.into(), day.into()) + 3).rem_euclid(7) as usize
}

/// Parses a strict `YYYY-MM-DD` calendar date (`year` 1970 to 9999, valid month and day).
pub fn parse_date(text: &str) -> Option<(i32, u32, u32)> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b[..4]
        .iter()
        .chain(&b[5..7])
        .chain(&b[8..10])
        .all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = text[..4].parse().ok()?;
    let month: u32 = text[5..7].parse().ok()?;
    let day: u32 = text[8..10].parse().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day));
    let (ry, rm, rd) = civil_from_days(days);
    (ry == i64::from(year) && rm == i64::from(month) && rd == i64::from(day))
        .then_some((year, month, day))
}

impl Calendar for Fixed {
    fn midnight(&self, ms: i64) -> i64 {
        self.days(ms) * DAY - self.offset()
    }

    fn year(&self, ms: i64) -> i32 {
        civil_from_days(self.days(ms)).0 as i32
    }

    fn hour(&self, ms: i64) -> u32 {
        ((ms + self.offset()).rem_euclid(DAY) / (60 * MINUTE)) as u32
    }

    fn clock(&self, ms: i64) -> String {
        let minutes = (ms + self.offset()).rem_euclid(DAY) / MINUTE;
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    }

    fn weekday(&self, ms: i64) -> String {
        // 1970-01-01 was a Thursday.
        WEEKDAYS[(self.days(ms) + 4).rem_euclid(7) as usize].to_string()
    }

    fn date(&self, ms: i64, with_year: bool) -> String {
        let (year, month, day) = civil_from_days(self.days(ms));
        let month = MONTHS[(month - 1) as usize];
        if with_year {
            format!("{day} {month} {year}")
        } else {
            format!("{day} {month}")
        }
    }
}

/// The time of day of `ms`, short, as the locale writes it.
pub fn clock(cal: &impl Calendar, ms: i64) -> String {
    cal.clock(ms)
}

/// The line an empty conversation opens with, for the hour of the day (0 to 23).
pub fn greeting(hour: u32) -> &'static str {
    match hour {
        0..5 => "It's late.",
        5..12 => "Good morning.",
        12..18 => "Good afternoon.",
        _ => "Good evening.",
    }
}

/// The first moment of the calendar day that `ms` falls in.
pub fn midnight(cal: &impl Calendar, ms: i64) -> i64 {
    cal.midnight(ms)
}

/// Whole calendar days apart; a day of 23 or 25 hours (the clocks changed) still counts as one.
fn days_apart(cal: &impl Calendar, ms: i64, now: i64) -> i64 {
    // Rounded half up, as the sum is of whole days plus at most an hour either way.
    cal.midnight(ms)
        .saturating_sub(cal.midnight(now))
        .saturating_add(DAY / 2)
        .div_euclid(DAY)
}

/// The day alone: "Today", "Tomorrow", "Yesterday", the weekday within six days either way ("Fri"), else the date ("12 Nov"; the year too when it is not this one).
pub fn day(cal: &impl Calendar, ms: i64, now: i64) -> String {
    match days_apart(cal, ms, now) {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        apart if apart.abs() <= 6 => cal.weekday(ms),
        _ => cal.date(ms, cal.year(ms) != cal.year(now)),
    }
}

/// When, short, for a row of a list: "Today 08:00", "Tomorrow 08:00", "Yesterday 11:41", the weekday and time
/// within six days either way ("Fri 17:30"), else the date alone.
/// The clock is the calendar's: 12 or 24 hours as its locale has it.
pub fn day_time(cal: &impl Calendar, ms: i64, now: i64) -> String {
    if days_apart(cal, ms, now).abs() <= 6 {
        format!("{} {}", day(cal, ms, now), cal.clock(ms))
    } else {
        day(cal, ms, now)
    }
}

/// How long something took, short: "12 s", "2 min 5 s", "1 h 4 min".
pub fn took(ms: i64) -> String {
    let s = (ms as f64 / 1000.0).round().max(0.0) as i64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_timestamps_do_not_overflow_days_apart() {
        struct Raw;
        impl Calendar for Raw {
            fn midnight(&self, ms: i64) -> i64 {
                ms
            }
            fn year(&self, _: i64) -> i32 {
                0
            }
            fn hour(&self, _: i64) -> u32 {
                0
            }
            fn clock(&self, _: i64) -> String {
                String::new()
            }
            fn weekday(&self, _: i64) -> String {
                String::new()
            }
            fn date(&self, _: i64, _: bool) -> String {
                "date".to_owned()
            }
        }

        assert!(days_apart(&Raw, i64::MAX, 0) > 6);
        assert!(days_apart(&Raw, i64::MAX, i64::MIN) > 6);
        assert!(days_apart(&Raw, i64::MIN, i64::MAX) < -6);
        assert!(days_apart(&Raw, i64::MIN, 0) < -6);
        assert!(days_apart(&Fixed(0), i64::MAX, 0) > 6);
        assert_eq!(day(&Raw, i64::MAX, i64::MIN), "date");
        assert_eq!(day_time(&Raw, i64::MIN, i64::MAX), "date");
    }
}
