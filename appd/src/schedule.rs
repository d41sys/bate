//! Schedule math for routines: validation, and the run slots of a schedule.
//!
//! A schedule is a wall time (`HH:MM`) in an IANA zone on the dates its
//! frequency selects, counting intervals from an anchor date. `minutes` and
//! `hourly` instead count real time from that wall time on the anchor date, so
//! a clock change neither skips nor repeats a run. Weeks start on
//! Monday. A wall time that does not exist (clocks jump forward) runs at the
//! first instant after the gap; one that happens twice (clocks go back) runs
//! at the earlier instant.

use jiff::civil::{Date, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Span, Timestamp, Unit};
use proto::routines::{
    Frequency, Schedule, SchedulePreview, Weekday, canonical_schedule, parse_natural_schedule,
};

const MAX_INTERVAL: u32 = 99;
/// `minutes` runs at most every 5 minutes (each run is a model call) and at least daily.
const MINUTES: std::ops::RangeInclusive<u32> = 5..=1440;
/// Periods searched for the next slot; one or two are ever needed.
const SEARCH_PERIODS: i64 = 8;
/// Slots stepped through when catching up before giving up on the exact newest one.
const MAX_CATCH_UP: usize = 10_000;

/// Checks a schedule and returns it in stored form: the zone filled in (the
/// Mac's when missing) under its canonical name, weekdays sorted, and the
/// fields that do not apply to the frequency cleared.
pub fn normalize(schedule: &Schedule) -> Result<Schedule, String> {
    let mut s = schedule.clone();
    let allowed = match s.frequency {
        Frequency::Minutes => MINUTES,
        _ => 1..=MAX_INTERVAL,
    };
    if !allowed.contains(&s.interval) {
        return Err(format!(
            "`schedule.interval` must be {} to {}",
            allowed.start(),
            allowed.end()
        ));
    }
    parse_time(&s.time)?;
    s.timezone = Some(match s.timezone.as_deref().map(str::trim) {
        None | Some("") => system_zone_name()?,
        Some(name) => {
            if name.len() > proto::routines::MAX_TIMEZONE_LEN {
                return Err(format!(
                    "`schedule.timezone` is too long (maximum {} bytes)",
                    proto::routines::MAX_TIMEZONE_LEN
                ));
            }
            let zone = TimeZone::get(name)
                .map_err(|_| format!("`schedule.timezone` `{name}` is not an IANA time zone"))?;
            zone.iana_name().unwrap_or(name).to_owned()
        }
    });
    if s.frequency == Frequency::Weekly {
        s.days_of_week.sort();
        s.days_of_week.dedup();
    } else {
        s.days_of_week.clear();
    }
    if !matches!(s.frequency, Frequency::Monthly | Frequency::Yearly) {
        s.month_day = None;
    }
    if s.frequency != Frequency::Yearly {
        s.month = None;
    }
    if s.month_day.is_some_and(|d| !(1..=31).contains(&d)) {
        return Err("`schedule.monthDay` must be 1 to 31".to_owned());
    }
    if s.month.is_some_and(|m| !(1..=12).contains(&m)) {
        return Err("`schedule.month` must be 1 to 12".to_owned());
    }
    Ok(s)
}

fn system_zone_name() -> Result<String, String> {
    TimeZone::system()
        .iana_name()
        .map(str::to_owned)
        .ok_or_else(|| "this Mac's time zone has no IANA name; set `schedule.timezone`".to_owned())
}

fn parse_time(text: &str) -> Result<Time, String> {
    let bad = || "`schedule.time` must be 24 h `HH:MM`".to_owned();
    let (h, m) = text.split_once(':').ok_or_else(bad)?;
    let digits = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return Err(bad());
    }
    let (h, m): (i8, i8) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    Time::new(h, m, 0, 0).map_err(|_| bad())
}

fn timestamp(ms: u64) -> Option<Timestamp> {
    Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()
}

/// The date `now_ms` falls on in the schedule's zone, as `YYYY-MM-DD`.
pub fn anchor_today(schedule: &Schedule, now_ms: u64) -> Result<String, String> {
    let zone = zone_of(schedule)?;
    let now = timestamp(now_ms).ok_or("clock out of range")?;
    Ok(now.to_zoned(zone).date().to_string())
}

fn zone_of(schedule: &Schedule) -> Result<TimeZone, String> {
    let name = schedule
        .timezone
        .as_deref()
        .ok_or("schedule has no time zone")?;
    TimeZone::get(name).map_err(|e| format!("time zone `{name}`: {e}"))
}

/// The run slots of a normalized schedule from an anchor date.
pub struct Slots<'a> {
    schedule: &'a Schedule,
    zone: TimeZone,
    time: Time,
    anchor: Date,
}

impl<'a> Slots<'a> {
    pub fn new(schedule: &'a Schedule, anchor: &str) -> Result<Slots<'a>, String> {
        Ok(Slots {
            schedule,
            zone: zone_of(schedule)?,
            time: parse_time(&schedule.time)?,
            anchor: anchor
                .parse()
                .map_err(|_| format!("bad anchor `{anchor}`"))?,
        })
    }

    /// First slot strictly after `after_ms`, in Unix ms.
    pub fn next_after(&self, after_ms: u64) -> Option<u64> {
        if let Some(step) = self.step_ms() {
            // `compatible`, not `instant`: in a clock gap that would start at the gap's end and
            // move every later run off the schedule's minute for good.
            let first = self
                .zone
                .to_ambiguous_timestamp(self.anchor.to_datetime(self.time))
                .compatible()
                .ok()?;
            let first = u64::try_from(first.as_millisecond()).ok()?;
            return Some(match after_ms.checked_sub(first) {
                Some(since) => first + (since / step + 1) * step,
                None => first,
            });
        }
        let after = timestamp(after_ms)?;
        let first = (self.period_of(after.to_zoned(self.zone.clone()).date())? - 1).max(0);
        for k in first..first + SEARCH_PERIODS {
            for date in self.dates_in(k)? {
                let at = self.instant(date)?;
                if at > after {
                    return u64::try_from(at.as_millisecond()).ok();
                }
            }
        }
        None
    }

    /// The length of one period of a frequency that counts real time.
    fn step_ms(&self) -> Option<u64> {
        let minutes = match self.schedule.frequency {
            Frequency::Minutes => 1,
            Frequency::Hourly => 60,
            _ => return None,
        };
        Some(u64::from(self.schedule.interval) * minutes * 60_000)
    }

    /// For a slot `from_ms` that is due at `now_ms`: the newest slot at or
    /// before `now_ms` (`from_ms` itself when no later one is due) and the
    /// first slot after `now_ms`.
    pub fn catch_up(&self, from_ms: u64, now_ms: u64) -> (u64, Option<u64>) {
        if let Some(step) = self.step_ms() {
            let next = self.next_after(now_ms);
            // The slot one step before the next one, unless that is before `from_ms`.
            let newest = next.and_then(|n| n.checked_sub(step)).unwrap_or(from_ms);
            return (newest.max(from_ms), next);
        }
        let mut newest = from_ms;
        for _ in 0..MAX_CATCH_UP {
            match self.next_after(newest) {
                Some(next) if next <= now_ms => newest = next,
                next => return (newest, next),
            }
        }
        (newest, self.next_after(now_ms))
    }

    /// Index of the period (day, week, month or year, counted in steps of
    /// `interval` from the anchor) that contains `date`.
    fn period_of(&self, date: Date) -> Option<i64> {
        let step = i64::from(self.schedule.interval);
        let a = self.anchor;
        let gap = match self.schedule.frequency {
            Frequency::Daily => i64::from(date.since((Unit::Day, a)).ok()?.get_days()),
            Frequency::Weekly => {
                i64::from(
                    week_start(date)?
                        .since((Unit::Day, week_start(a)?))
                        .ok()?
                        .get_days(),
                ) / 7
            }
            Frequency::Monthly => month_index(date) - month_index(a),
            Frequency::Yearly => i64::from(date.year() - a.year()),
            // Counted in real time by `next_after`, not in dates.
            Frequency::Minutes | Frequency::Hourly => return None,
        };
        Some(gap.div_euclid(step))
    }

    /// The dates of period `k`, earliest first, never before the anchor.
    fn dates_in(&self, k: i64) -> Option<Vec<Date>> {
        let s = self.schedule;
        let a = self.anchor;
        let offset = k * i64::from(s.interval);
        let dates = match s.frequency {
            Frequency::Daily => vec![add_days(a, offset)?],
            Frequency::Weekly => {
                let start = add_days(week_start(a)?, offset * 7)?;
                let days: Vec<i64> = if s.days_of_week.is_empty() {
                    vec![i64::from(a.weekday().to_monday_zero_offset())]
                } else {
                    s.days_of_week.iter().map(|d| weekday_offset(*d)).collect()
                };
                days.into_iter()
                    .map(|d| add_days(start, d))
                    .collect::<Option<_>>()?
            }
            Frequency::Monthly => {
                let total = month_index(a) + offset;
                vec![clamped(
                    total.div_euclid(12),
                    total.rem_euclid(12) + 1,
                    s.month_day.unwrap_or(a.day() as u32),
                )?]
            }
            Frequency::Yearly => {
                let month = s.month.unwrap_or(a.month() as u32);
                vec![clamped(
                    i64::from(a.year()) + offset,
                    i64::from(month),
                    s.month_day.unwrap_or(a.day() as u32),
                )?]
            }
            Frequency::Minutes | Frequency::Hourly => return None,
        };
        Some(dates.into_iter().filter(|d| *d >= a).collect())
    }

    /// The instant the schedule's time on `date` runs at.
    fn instant(&self, date: Date) -> Option<Timestamp> {
        let local = self
            .zone
            .to_ambiguous_timestamp(date.to_datetime(self.time));
        match local.offset() {
            AmbiguousOffset::Fold { .. } => local.earlier().ok(),
            AmbiguousOffset::Gap { .. } => {
                // `compatible` lands past the gap by the time's distance into it; the
                // transition that ends the gap is the last one at or before that.
                let shifted = local
                    .compatible()
                    .ok()?
                    .checked_add(SignedDuration::from_nanos(1))
                    .ok()?;
                self.zone.preceding(shifted).next().map(|t| t.timestamp())
            }
            AmbiguousOffset::Unambiguous { .. } => local.compatible().ok(),
        }
    }
}

fn weekday_offset(day: Weekday) -> i64 {
    day as i64
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    date.checked_add(Span::new().try_days(days).ok()?).ok()
}

fn week_start(date: Date) -> Option<Date> {
    add_days(date, -i64::from(date.weekday().to_monday_zero_offset()))
}

fn month_index(date: Date) -> i64 {
    i64::from(date.year()) * 12 + i64::from(date.month()) - 1
}

/// `year-month-day` with the day clamped to the month's last day.
fn clamped(year: i64, month: i64, day: u32) -> Option<Date> {
    let (year, month) = (i16::try_from(year).ok()?, i8::try_from(month).ok()?);
    let last = Date::new(year, month, 1).ok()?.days_in_month();
    Date::new(year, month, i8::try_from(day).ok()?.min(last)).ok()
}

fn format_offset(offset: jiff::tz::Offset) -> String {
    let total = offset.seconds();
    let sign = if total < 0 { '-' } else { '+' };
    let abs = total.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    format!("{sign}{hours:02}:{mins:02}")
}

fn format_zoned(z: &jiff::Zoned) -> String {
    let wd = match z.weekday() {
        jiff::civil::Weekday::Monday => "Mon",
        jiff::civil::Weekday::Tuesday => "Tue",
        jiff::civil::Weekday::Wednesday => "Wed",
        jiff::civil::Weekday::Thursday => "Thu",
        jiff::civil::Weekday::Friday => "Fri",
        jiff::civil::Weekday::Saturday => "Sat",
        jiff::civil::Weekday::Sunday => "Sun",
    };
    let d = z.date();
    let t = z.time();
    format!(
        "{wd}, {:04}-{:02}-{:02} {:02}:{:02} ({})",
        d.year(),
        d.month(),
        d.day(),
        t.hour(),
        t.minute(),
        format_offset(z.offset())
    )
}

/// Computes a pure, DST-aware preview of the next 3 fire times for `schedule` after `now_ms`.
pub fn preview(schedule: &Schedule, now_ms: u64) -> Result<SchedulePreview, String> {
    let normal = normalize(schedule)?;
    let tz_name = normal
        .timezone
        .clone()
        .ok_or_else(|| "schedule has no time zone".to_owned())?;
    let zone = zone_of(&normal)?;
    let anchor = anchor_today(&normal, now_ms)?;
    let slots = Slots::new(&normal, &anchor)?;

    let mut cursor = now_ms;
    let mut next_runs = [0i64; 3];
    let mut next_runs_formatted = [String::new(), String::new(), String::new()];
    let mut dst_note: Option<String> = None;
    let mut offsets = Vec::with_capacity(3);

    for i in 0..3 {
        let ms = slots
            .next_after(cursor)
            .ok_or_else(|| "schedule has no upcoming runs".to_owned())?;
        let ms_i64 = i64::try_from(ms).map_err(|_| "run time out of range".to_owned())?;
        let ts =
            Timestamp::from_millisecond(ms_i64).map_err(|_| "run time out of range".to_owned())?;
        let zoned = ts.to_zoned(zone.clone());
        next_runs[i] = ms_i64;
        next_runs_formatted[i] = format_zoned(&zoned);
        offsets.push(zoned.offset());

        if dst_note.is_none() && slots.step_ms().is_none() {
            let local = zone.to_ambiguous_timestamp(zoned.date().to_datetime(slots.time));
            match local.offset() {
                AmbiguousOffset::Gap { .. } => {
                    dst_note = Some(format!(
                        "On {}, {} falls in a spring-forward clock gap in {tz_name}; this run shifts to {:02}:{:02} ({}) when the gap ends.",
                        zoned.date(),
                        normal.time,
                        zoned.time().hour(),
                        zoned.time().minute(),
                        format_offset(zoned.offset()),
                    ));
                }
                AmbiguousOffset::Fold { .. } => {
                    dst_note = Some(format!(
                        "On {}, {} repeats during a fall-back clock change in {tz_name}; this run uses the earlier instant ({}).",
                        zoned.date(),
                        normal.time,
                        format_offset(zoned.offset()),
                    ));
                }
                AmbiguousOffset::Unambiguous { .. } => {}
            }
        }
        cursor = ms;
    }

    if dst_note.is_none()
        && let Some(shift) = offsets.windows(2).find(|w| w[0] != w[1])
    {
        let from = format_offset(shift[0]);
        let to = format_offset(shift[1]);
        dst_note = Some(if slots.step_ms().is_some() {
            format!(
                "Clock offset changes across these runs in {tz_name} ({from} to {to}); interval schedules count elapsed real time."
            )
        } else {
            format!(
                "Clock offset changes across these runs in {tz_name} ({from} to {to}); wall time stays at {}.",
                normal.time
            )
        });
    }

    Ok(SchedulePreview {
        canonical: canonical_schedule(&normal),
        timezone: tz_name,
        schedule: normal,
        next_runs,
        next_runs_formatted,
        dst_note,
    })
}

/// Parses a plain-English schedule and returns its DST-aware next-3-runs preview.
pub fn preview_natural(
    input: &str,
    default_tz: &str,
    now_ms: u64,
) -> Result<SchedulePreview, String> {
    let parsed = parse_natural_schedule(input, default_tz)?;
    preview(&parsed.schedule, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(frequency: Frequency, time: &str, zone: &str) -> Schedule {
        Schedule {
            frequency,
            interval: 1,
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time: time.to_owned(),
            timezone: Some(zone.to_owned()),
        }
    }

    fn ms(rfc3339: &str) -> u64 {
        rfc3339.parse::<Timestamp>().unwrap().as_millisecond() as u64
    }

    fn at(schedule: &Schedule, anchor: &str, after: &str) -> Option<String> {
        let normal = normalize(schedule).unwrap();
        let slots = Slots::new(&normal, anchor).unwrap();
        slots
            .next_after(ms(after))
            .map(|n| Timestamp::from_millisecond(n as i64).unwrap().to_string())
    }

    #[test]
    fn a_time_inside_the_spring_forward_gap_runs_when_the_gap_ends() {
        let s = schedule(Frequency::Daily, "02:30", "America/New_York");
        // 2026-03-08 02:00 EST becomes 03:00 EDT; the gap ends at 07:00Z.
        assert_eq!(
            at(&s, "2026-03-07", "2026-03-07T12:00:00Z").unwrap(),
            "2026-03-08T07:00:00Z"
        );
        // The first minute of the gap behaves the same.
        let s = schedule(Frequency::Daily, "02:00", "America/New_York");
        assert_eq!(
            at(&s, "2026-03-07", "2026-03-07T12:00:00Z").unwrap(),
            "2026-03-08T07:00:00Z"
        );
        // The day after, 02:30 exists again (EDT).
        let s = schedule(Frequency::Daily, "02:30", "America/New_York");
        assert_eq!(
            at(&s, "2026-03-07", "2026-03-08T08:00:00Z").unwrap(),
            "2026-03-09T06:30:00Z"
        );
    }

    #[test]
    fn a_time_repeated_by_fall_back_runs_at_the_earlier_instant() {
        let s = schedule(Frequency::Daily, "01:30", "America/New_York");
        // 2026-11-01 01:30 happens at 05:30Z (EDT) and again at 06:30Z (EST).
        assert_eq!(
            at(&s, "2026-10-31", "2026-10-31T12:00:00Z").unwrap(),
            "2026-11-01T05:30:00Z"
        );
        assert_eq!(
            at(&s, "2026-10-31", "2026-11-01T05:30:00Z").unwrap(),
            "2026-11-02T06:30:00Z"
        );
    }

    #[test]
    fn monthly_day_clamps_to_the_last_day_of_the_month() {
        let mut s = schedule(Frequency::Monthly, "09:00", "UTC");
        s.month_day = Some(31);
        assert_eq!(
            at(&s, "2026-01-31", "2026-01-31T09:00:00Z").unwrap(),
            "2026-02-28T09:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-01-31", "2026-02-28T09:00:00Z").unwrap(),
            "2026-03-31T09:00:00Z"
        );
        // Leap year.
        assert_eq!(
            at(&s, "2028-01-31", "2028-01-31T09:00:00Z").unwrap(),
            "2028-02-29T09:00:00Z"
        );
    }

    #[test]
    fn monthly_without_a_day_uses_the_anchor_day() {
        let s = schedule(Frequency::Monthly, "09:00", "UTC");
        assert_eq!(
            at(&s, "2026-01-30", "2026-01-30T09:00:00Z").unwrap(),
            "2026-02-28T09:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-01-30", "2026-02-28T09:00:00Z").unwrap(),
            "2026-03-30T09:00:00Z"
        );
    }

    #[test]
    fn yearly_leap_day_clamps_in_other_years() {
        let mut s = schedule(Frequency::Yearly, "08:00", "UTC");
        s.month = Some(2);
        s.month_day = Some(29);
        assert_eq!(
            at(&s, "2027-06-01", "2027-06-01T00:00:00Z").unwrap(),
            "2028-02-29T08:00:00Z"
        );
        assert_eq!(
            at(&s, "2027-06-01", "2028-02-29T08:00:00Z").unwrap(),
            "2029-02-28T08:00:00Z"
        );
    }

    #[test]
    fn intervals_count_from_the_anchor() {
        let mut s = schedule(Frequency::Daily, "10:00", "UTC");
        s.interval = 3;
        // Anchored on the 1st: the 1st, 4th, 7th... A time already past on the anchor day is skipped.
        assert_eq!(
            at(&s, "2026-06-01", "2026-06-01T12:00:00Z").unwrap(),
            "2026-06-04T10:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-06-01", "2026-06-04T10:00:00Z").unwrap(),
            "2026-06-07T10:00:00Z"
        );
        // Long after the anchor.
        assert_eq!(
            at(&s, "2026-06-01", "2026-12-31T00:00:00Z").unwrap(),
            "2026-12-31T10:00:00Z"
        );
    }

    #[test]
    fn every_other_week_on_two_weekdays() {
        let mut s = schedule(Frequency::Weekly, "07:00", "UTC");
        s.interval = 2;
        s.days_of_week = vec![Weekday::Wed, Weekday::Mon];
        // Anchor Wed 2026-06-03: that week is week 0, so Mon 06-01 is before the anchor.
        assert_eq!(
            at(&s, "2026-06-03", "2026-06-03T06:00:00Z").unwrap(),
            "2026-06-03T07:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-06-03", "2026-06-03T07:00:00Z").unwrap(),
            "2026-06-15T07:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-06-03", "2026-06-15T07:00:00Z").unwrap(),
            "2026-06-17T07:00:00Z"
        );
        assert_eq!(
            at(&s, "2026-06-03", "2026-06-17T07:00:00Z").unwrap(),
            "2026-06-29T07:00:00Z"
        );
    }

    #[test]
    fn weekly_without_days_uses_the_anchor_weekday() {
        let s = schedule(Frequency::Weekly, "07:00", "UTC");
        // 2026-06-03 is a Wednesday.
        assert_eq!(
            at(&s, "2026-06-03", "2026-06-03T07:00:00Z").unwrap(),
            "2026-06-10T07:00:00Z"
        );
    }

    #[test]
    fn the_zone_decides_the_calendar_day() {
        let s = schedule(Frequency::Daily, "23:30", "Pacific/Auckland");
        // 23:30 NZST (UTC+12 in June) on 2026-06-10 is 11:30Z the same day.
        assert_eq!(
            at(&s, "2026-06-10", "2026-06-10T00:00:00Z").unwrap(),
            "2026-06-10T11:30:00Z"
        );
    }

    #[test]
    fn catching_up_finds_the_newest_due_slot_and_the_next_one() {
        let s = normalize(&schedule(Frequency::Daily, "09:00", "UTC")).unwrap();
        let slots = Slots::new(&s, "2026-06-01").unwrap();
        let (newest, next) = slots.catch_up(ms("2026-06-02T09:00:00Z"), ms("2026-06-05T10:00:00Z"));
        assert_eq!(newest, ms("2026-06-05T09:00:00Z"));
        assert_eq!(next, Some(ms("2026-06-06T09:00:00Z")));
        // Only the slot itself is due.
        let (newest, next) = slots.catch_up(ms("2026-06-02T09:00:00Z"), ms("2026-06-02T09:00:20Z"));
        assert_eq!(
            (newest, next),
            (ms("2026-06-02T09:00:00Z"), Some(ms("2026-06-03T09:00:00Z")))
        );
    }

    #[test]
    fn hourly_runs_every_n_hours_from_the_time_on_the_anchor_day() {
        let mut s = schedule(Frequency::Hourly, "09:15", "UTC");
        s.interval = 2;
        let next = |after: &str| at(&s, "2026-01-01", after).unwrap();
        // Not before the first slot.
        assert_eq!(next("2026-01-01T03:00:00Z"), "2026-01-01T09:15:00Z");
        assert_eq!(next("2026-01-01T09:15:00Z"), "2026-01-01T11:15:00Z");
        assert_eq!(next("2026-01-01T23:30:00Z"), "2026-01-02T01:15:00Z");
    }

    #[test]
    fn hourly_counts_real_hours_across_a_clock_change() {
        let s = schedule(Frequency::Hourly, "00:30", "America/New_York");
        // 01:30 EST is 06:30Z; an hour later the wall clock reads 03:30 EDT.
        assert_eq!(
            at(&s, "2026-03-08", "2026-03-08T06:30:00Z").unwrap(),
            "2026-03-08T07:30:00Z"
        );
        // Clocks go back: 01:30 happens twice (05:30Z and 06:30Z) and both are runs.
        let s = schedule(Frequency::Hourly, "01:30", "America/New_York");
        assert_eq!(
            at(&s, "2026-10-31", "2026-11-01T05:30:00Z").unwrap(),
            "2026-11-01T06:30:00Z"
        );
    }

    #[test]
    fn an_hourly_start_inside_a_clock_gap_keeps_its_minute() {
        let s = schedule(Frequency::Hourly, "02:30", "America/New_York");
        // 02:30 does not exist on 2026-03-08; the runs stay at half past, from 03:30 EDT.
        assert_eq!(
            at(&s, "2026-03-08", "2026-03-08T05:00:00Z").unwrap(),
            "2026-03-08T07:30:00Z"
        );
        assert_eq!(
            at(&s, "2026-03-08", "2026-03-08T07:30:00Z").unwrap(),
            "2026-03-08T08:30:00Z"
        );
    }

    #[test]
    fn minutes_run_every_n_minutes_and_catch_up_to_the_newest_slot() {
        let mut s = schedule(Frequency::Minutes, "00:00", "UTC");
        s.interval = 30;
        assert_eq!(
            at(&s, "2026-01-01", "2026-01-01T10:07:00Z").unwrap(),
            "2026-01-01T10:30:00Z"
        );
        let normal = normalize(&s).unwrap();
        let slots = Slots::new(&normal, "2026-01-01").unwrap();
        // Down from 10:00 for a month: one newest slot, and the one after now.
        assert_eq!(
            slots.catch_up(ms("2026-01-01T10:00:00Z"), ms("2026-02-01T10:40:00Z")),
            (ms("2026-02-01T10:30:00Z"), Some(ms("2026-02-01T11:00:00Z")))
        );
    }

    #[test]
    fn an_interval_must_fit_its_frequency() {
        let mut s = schedule(Frequency::Minutes, "00:00", "UTC");
        for (interval, ok) in [(4, false), (5, true), (1440, true), (1441, false)] {
            s.interval = interval;
            assert_eq!(normalize(&s).is_ok(), ok, "{interval} minutes");
        }
        let mut s = schedule(Frequency::Hourly, "00:00", "UTC");
        s.interval = 100;
        assert!(normalize(&s).unwrap_err().contains("schedule.interval"));
    }

    #[test]
    fn normalizing_fills_the_zone_and_clears_what_does_not_apply() {
        let mut s = schedule(Frequency::Daily, "09:00", "america/new_york");
        s.days_of_week = vec![Weekday::Fri];
        s.month_day = Some(5);
        s.month = Some(3);
        let n = normalize(&s).unwrap();
        assert_eq!(n.timezone.as_deref(), Some("America/New_York"));
        assert!(n.days_of_week.is_empty() && n.month_day.is_none() && n.month.is_none());

        let mut w = schedule(Frequency::Weekly, "09:00", "UTC");
        w.days_of_week = vec![Weekday::Sun, Weekday::Mon, Weekday::Sun];
        assert_eq!(
            normalize(&w).unwrap().days_of_week,
            vec![Weekday::Mon, Weekday::Sun]
        );
    }

    #[test]
    fn bad_schedules_name_the_field() {
        let ok = schedule(Frequency::Monthly, "09:00", "UTC");
        let with = |f: &dyn Fn(&mut Schedule)| {
            let mut s = ok.clone();
            f(&mut s);
            normalize(&s).unwrap_err()
        };
        assert!(with(&|s| s.interval = 0).contains("schedule.interval"));
        assert!(with(&|s| s.interval = 100).contains("schedule.interval"));
        assert!(with(&|s| s.time = "9:00".into()).contains("schedule.time"));
        assert!(with(&|s| s.time = "24:00".into()).contains("schedule.time"));
        assert!(with(&|s| s.time = "09:60".into()).contains("schedule.time"));
        assert!(with(&|s| s.month_day = Some(32)).contains("schedule.monthDay"));
        assert!(with(&|s| s.timezone = Some("Mars/Base".into())).contains("schedule.timezone"));
        let mut yearly = ok.clone();
        yearly.frequency = Frequency::Yearly;
        yearly.month = Some(13);
        assert!(normalize(&yearly).unwrap_err().contains("schedule.month"));
    }

    #[test]
    fn preview_handles_spring_forward_gap_and_emits_dst_note() {
        // 2026-03-08 02:00 EST -> 03:00 EDT in America/New_York (gap ends at 07:00Z).
        let p = preview_natural(
            "every day at 2:30 AM America/New_York",
            "UTC",
            ms("2026-03-07T06:00:00Z"),
        )
        .unwrap();
        assert_eq!(p.canonical, "Every day at 02:30");
        assert_eq!(p.timezone, "America/New_York");
        assert_eq!(
            p.next_runs,
            [
                ms("2026-03-07T07:30:00Z") as i64,
                ms("2026-03-08T07:00:00Z") as i64,
                ms("2026-03-09T06:30:00Z") as i64,
            ]
        );
        assert_eq!(
            p.next_runs_formatted,
            [
                "Sat, 2026-03-07 02:30 (-05:00)",
                "Sun, 2026-03-08 03:00 (-04:00)",
                "Mon, 2026-03-09 02:30 (-04:00)",
            ]
        );
        let note = p.dst_note.as_deref().expect("spring-forward DST note");
        assert!(
            note.contains("spring-forward") && note.contains("03:00"),
            "{note}"
        );
    }

    #[test]
    fn preview_handles_fall_back_fold_and_emits_dst_note() {
        // 2026-11-01 01:30 happens at 05:30Z (EDT, -04:00) and again at 06:30Z (EST, -05:00).
        let p = preview_natural(
            "daily at 01:30 America/New_York",
            "UTC",
            ms("2026-10-31T04:00:00Z"),
        )
        .unwrap();
        assert_eq!(
            p.next_runs,
            [
                ms("2026-10-31T05:30:00Z") as i64,
                ms("2026-11-01T05:30:00Z") as i64,
                ms("2026-11-02T06:30:00Z") as i64,
            ]
        );
        assert_eq!(
            p.next_runs_formatted,
            [
                "Sat, 2026-10-31 01:30 (-04:00)",
                "Sun, 2026-11-01 01:30 (-04:00)",
                "Mon, 2026-11-02 01:30 (-05:00)",
            ]
        );
        let note = p.dst_note.as_deref().expect("fall-back DST note");
        assert!(
            note.contains("fall-back") && note.contains("earlier"),
            "{note}"
        );
    }

    #[test]
    fn preview_rejects_unknown_iana_timezone() {
        let err = preview_natural(
            "every day at 9am Mars/Olympus_Mons",
            "UTC",
            ms("2026-06-01T00:00:00Z"),
        )
        .unwrap_err();
        assert!(err.contains("IANA time zone"), "{err}");
    }

    #[test]
    fn preview_has_no_dst_note_in_utc() {
        let p = preview_natural(
            "every weekday at 9:30 AM UTC",
            "UTC",
            ms("2026-06-05T08:00:00Z"), // Friday 08:00Z
        )
        .unwrap();
        assert_eq!(p.canonical, "Weekdays at 09:30");
        assert_eq!(p.timezone, "UTC");
        assert_eq!(p.dst_note, None);
        // Fri 06-05, Mon 06-08, Tue 06-09
        assert_eq!(
            p.next_runs,
            [
                ms("2026-06-05T09:30:00Z") as i64,
                ms("2026-06-08T09:30:00Z") as i64,
                ms("2026-06-09T09:30:00Z") as i64,
            ]
        );
    }

    #[test]
    fn preview_catches_mid_sequence_dst_offset_shift_every_six_months() {
        // Every 6 months on the 15th at 09:00 in America/New_York:
        // Run 1: 2026-01-15 (-05:00)
        // Run 2: 2026-07-15 (-04:00)
        // Run 3: 2027-01-15 (-05:00)
        // offsets[0] == offsets[2] == -05:00, while offsets[1] == -04:00.
        let p = preview_natural(
            "every 6 months on the 15th at 9am America/New_York",
            "UTC",
            ms("2026-01-01T12:00:00Z"),
        )
        .unwrap();
        assert_eq!(
            p.next_runs_formatted,
            [
                "Thu, 2026-01-15 09:00 (-05:00)",
                "Wed, 2026-07-15 09:00 (-04:00)",
                "Fri, 2027-01-15 09:00 (-05:00)",
            ]
        );
        let note = p.dst_note.as_deref().expect("mid-sequence DST note");
        assert!(
            note.contains("-05:00 to -04:00") && note.contains("America/New_York"),
            "{note}"
        );
    }

    #[test]
    fn normalize_rejects_oversized_timezone_without_echoing() {
        let huge = format!("America/{}", "Z".repeat(proto::routines::MAX_TIMEZONE_LEN));
        let s = schedule(Frequency::Daily, "09:00", &huge);
        let err = normalize(&s).unwrap_err();
        assert!(err.contains("too long"), "{err}");
        assert!(!err.contains("ZZZZ"), "error must not echo giant tz: {err}");
    }
}
