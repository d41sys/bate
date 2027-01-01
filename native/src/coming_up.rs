//! **Coming up** on Today: the events of the next 24 hours from the calendars of this Mac, and
//! **Prepare me**, which puts one in the message box of a new conversation. The window reads them
//! itself: no service, bot or device is given the list. Off until the person presses **Show my
//! calendar**; before that, macOS is asked for nothing.

use crate::addons;
use crate::app::{App, COMPOSER, Screen};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::jobs;
use crate::reveal::mark_unseen;
use crate::settings;
use crate::state::Bot;
use crate::talk::passage;
use crate::times::{self, Calendar};
use crate::today::{self, Tab};
use crate::tokens::*;
use crate::zone::Zone;
use std::path::PathBuf;
use std::sync::Arc;
use weft::{Act, Cx, El, col};

type V = El<App>;

const DAY: i64 = 86_400_000;
/// How many events are listed.
const SHOWN: usize = 5;
/// How many characters of an event's title and of its place are taken.
const MAX_WORDS: usize = 300;
/// The key of the section, and of what became of keeping the choice.
const SECTION: &str = "group-coming-up";
const KEPT: &str = "today:calendar";
/// The page of System Settings on which macOS lets an app read the calendars.
pub const SETTINGS_PAGE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars";

/// One event, or one occurrence of an event that repeats. Times are Unix milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    pub title: String,
    pub place: String,
    pub calendar: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// It was cancelled, or the person declined it.
    pub off: bool,
}

/// What came of reading the calendars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// macOS has not asked the person yet, and was not to.
    Unasked,
    Refused,
    /// This program is in no app that says what it wants the calendars for: macOS ends a program
    /// that asks without.
    NoApp,
    /// There is no calendar on this Mac.
    NoCalendar,
    Events(Vec<Event>),
}

/// Where the events come from. `done` gets what came of it, from any thread; `ask` lets macOS ask
/// the person. Never waits.
pub trait Source: Send + Sync {
    fn read(&self, from: i64, to: i64, ask: bool, done: Box<dyn FnOnce(Reading) + Send>);
}

/// No calendars: a window nobody sits at.
struct Nowhere;

impl Source for Nowhere {
    fn read(&self, _: i64, _: i64, _: bool, done: Box<dyn FnOnce(Reading) + Send>) {
        done(Reading::NoApp);
    }
}

pub struct Page {
    source: Arc<dyn Source>,
    /// Where the choice is kept; none keeps nothing.
    store: Option<PathBuf>,
    on: bool,
    /// How many readings were asked for: only the answer to the last one counts.
    asked: u64,
    /// The person pressed the button, and macOS may be asking them.
    asking: bool,
    read: Option<Reading>,
    /// The bot chosen to prepare the person; empty before one is.
    bot: String,
}

impl Default for Page {
    fn default() -> Page {
        Page {
            source: Arc::new(Nowhere),
            store: None,
            on: false,
            asked: 0,
            asking: false,
            read: None,
            bot: String::new(),
        }
    }
}

impl Page {
    /// Takes up the choice kept in `file`, and keeps it there from now on.
    pub fn keep_in(&mut self, file: PathBuf) {
        self.on = std::fs::read_to_string(&file).is_ok_and(|says| says.trim() == "on");
        self.store = Some(file);
    }

    pub fn read_from(&mut self, source: Arc<dyn Source>) {
        self.source = source;
    }

    /// The same calendars, for another window.
    pub fn share(&mut self, other: &Page) {
        self.source = other.source.clone();
    }

    /// The person chose this before the window opened.
    pub fn start_on(&mut self) {
        self.on = true;
    }
}

/// The calendars of this Mac, for the program's own windows.
#[cfg(target_os = "macos")]
pub fn install_system(app: &mut App) {
    let tell = app.windows_teller();
    app.coming_up.read_from(Arc::new(system::Mac::new(move || {
        tell(|app, _| again(app))
    })));
}

fn in_sight(app: &App) -> bool {
    app.screen == Screen::Today && app.today.tab == Tab::Now
}

/// Reads the next day's events if they are on and in sight: when Today is entered, once a minute
/// there, and when the calendars changed.
pub fn again(app: &mut App) {
    if app.coming_up.on && in_sight(app) {
        read(app, false);
    }
}

/// The person is back in Bate, perhaps from System Settings.
pub fn came_back(app: &mut App) {
    if app.coming_up.read == Some(Reading::Refused) {
        again(app);
    }
}

fn read(app: &mut App, ask: bool) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    let from = app.now_ms();
    let page = &mut app.coming_up;
    page.asked += 1;
    let nth = page.asked;
    page.source.read(
        from,
        from + DAY,
        ask,
        Box::new(move |reading| {
            proxy.send(move |app: &mut App, _| {
                if app.coming_up.on && app.coming_up.asked == nth {
                    take(app, reading);
                }
            });
        }),
    );
}

fn take(app: &mut App, mut reading: Reading) {
    if let Reading::Events(events) = &mut reading {
        for event in events {
            for said in [&mut event.title, &mut event.place, &mut event.calendar] {
                *said = one_line(said);
            }
        }
    }
    let page = &mut app.coming_up;
    page.asking = false;
    // macOS has forgotten the answer: the button asks anew.
    page.on = reading != Reading::Unasked;
    page.read = Some(reading);
}

/// What somebody else wrote, as one line of bounded length: line breaks and control characters
/// are spaces, and what hides in it or turns it round is in plain view.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    let parts = text.split(|c: char| c.is_whitespace() || c.is_control());
    for part in parts.filter(|p| !p.is_empty()) {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(part);
        if let Some((at, _)) = line.char_indices().nth(MAX_WORDS) {
            line.truncate(at);
            line.push('…');
            break;
        }
    }
    mark_unseen(&line).unwrap_or(line)
}

/// Shows the calendar, or no longer does, in every window; the choice is kept.
fn set(app: &mut App, on: bool) {
    let kept = settings::keep(
        app.coming_up.store.as_deref(),
        if on { "on" } else { "off" },
    );
    settings::say_kept(app, KEPT, kept);
    turn(app, on);
    if on {
        app.coming_up.asking = true;
        read(app, true);
    }
    app.tell_windows(move |app, _| {
        if app.coming_up.on != on {
            turn(app, on);
            again(app);
        }
    });
}

fn turn(app: &mut App, on: bool) {
    let page = &mut app.coming_up;
    page.on = on;
    page.asking = false;
    page.read = None;
}

/// The events that are on now or begin within a day of `now`, in order of time; those of a whole
/// day after the others of that day.
fn coming<'a>(events: &'a [Event], now: i64, zone: &Zone) -> Vec<&'a Event> {
    let mut coming: Vec<&Event> = (events.iter())
        .filter(|e| !e.off && e.start < now + DAY && (e.end > now || e.start >= now))
        .collect();
    coming.sort_by_key(|e| {
        let day = zone.midnight(e.start.max(now));
        (day, e.all_day, e.start, e.end)
    });
    coming
}

fn same_day(zone: &Zone, a: i64, b: i64) -> bool {
    zone.midnight(a) == zone.midnight(b)
}

/// The last moment that is still of the event: one that ends at midnight is not of the next day.
fn last_of(event: &Event) -> i64 {
    (event.end - 1).max(event.start)
}

/// When it is, as the row says it.
fn when(zone: &Zone, event: &Event, now: i64) -> String {
    let from = event.start.max(now);
    if event.all_day {
        let (day, last) = (times::day(zone, from, now), last_of(event));
        return if same_day(zone, from, last) {
            format!("{day}, all day")
        } else {
            format!("{day}, all day until {}", times::day(zone, last, now))
        };
    }
    let end = if same_day(zone, from, event.end) {
        zone.clock(event.end)
    } else {
        times::day_time(zone, event.end, now)
    };
    if event.start <= now {
        format!("Now, until {end}")
    } else if event.end <= event.start {
        times::day_time(zone, event.start, now)
    } else {
        format!("{} – {end}", times::day_time(zone, event.start, now))
    }
}

/// When it is, with its dates: a message is read on other days too.
fn dated(zone: &Zone, event: &Event) -> String {
    let day = |ms| format!("{} {}", zone.weekday(ms), zone.date(ms, true));
    let last = last_of(event);
    if event.all_day {
        return if same_day(zone, event.start, last) {
            format!("{}, all day", day(event.start))
        } else {
            format!("{} – {}, all day", day(event.start), day(last))
        };
    }
    let start = format!("{}, {}", day(event.start), zone.clock(event.start));
    if event.end <= event.start {
        start
    } else if same_day(zone, event.start, event.end) {
        format!("{start} – {}", zone.clock(event.end))
    } else {
        format!("{start} – {}, {}", day(event.end), zone.clock(event.end))
    }
}

/// What the message box gets: the person's request, and the event under it as a quote, since
/// others write invitations.
fn request(zone: &Zone, event: &Event) -> String {
    let mut lines = vec![
        title(event).to_owned(),
        format!("When: {}", dated(zone, event)),
    ];
    if !event.place.is_empty() {
        lines.push(format!("Where: {}", event.place));
    }
    passage::below("Prepare me for this:", &passage::quoted(&lines.join("\n")))
}

fn title(event: &Event) -> &str {
    match event.title.as_str() {
        "" => "Untitled event",
        title => title,
    }
}

/// The bot that prepares the person: the chosen one, else the first that is not paused.
fn preparer(app: &App) -> Option<&Bot> {
    let chosen = &app.coming_up.bot;
    jobs::bot_for(app, chosen, |b| !b.paused || b.id == *chosen).or(app.state.bots.first())
}

fn prepare(app: &mut App, act: &mut Act, event: &Event) {
    let Some(bot) = preparer(app).map(|b| b.id.clone()) else {
        return;
    };
    let words = request(&app.zone, event);
    if app.new_conversation_with(&bot, &words) {
        act.focus(COMPOSER);
        act.set_caret(COMPOSER, app.text.len());
    }
}

/// The section, once it is on.
pub fn view(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let page = &app.coming_up;
    if !page.on {
        return None;
    }
    let off = forms::action(k, "coming-up-off", "Turn off", Kind::Ghost, true, true)
        .label("Turn off: stop showing my calendar")
        .on_press(|app: &mut App| set(app, false));
    let line = |says: &str| today::quiet(k, says);
    let content = match &page.read {
        _ if page.asking => line("macOS asks whether Bate may read your calendars."),
        None | Some(Reading::Unasked) => line("Reading your calendars…"),
        Some(Reading::NoApp) => line(
            "This copy of Bate runs outside its app, so macOS does not let it ask for your calendars. Open Bate.app to see them.",
        ),
        Some(Reading::NoCalendar) => {
            line("There is no calendar on this Mac. Add an account in the Calendar app.")
        }
        Some(Reading::Refused) => refused(k),
        Some(Reading::Events(events)) => match coming(events, app.now, &app.zone) {
            events if events.is_empty() => line("Nothing in the next 24 hours."),
            events => listed(app, cx, k, &events),
        },
    };
    Some(
        col()
            .key(SECTION)
            .gap(SPACE_2)
            .child(forms::head(k, "Coming up", Some(off)))
            .child(content)
            .children(forms::failure(app, k, KEPT)),
    )
}

/// The quiet line while it is off.
pub fn offer(app: &App, k: &Tokens) -> Option<V> {
    if app.coming_up.on {
        return None;
    }
    let says = today::quiet(
        k,
        "See the next events of your calendar here, and let a bot prepare you for one.",
    );
    let show = forms::action(
        k,
        "coming-up-show",
        "Show my calendar",
        Kind::Fill,
        true,
        true,
    )
    .on_press_with(|app: &mut App, act| {
        set(app, true);
        act.glide_into_view(SECTION);
    });
    Some(
        col()
            .key("coming-up-offer")
            .child(addons::tile_line(says.w(0.0).grow(1.0), vec![show]))
            .children(forms::failure(app, k, KEPT)),
    )
}

fn refused(k: &Tokens) -> V {
    let says = "macOS does not let Bate read your calendars. In System Settings, under Privacy & Security, Calendars, give Bate full access, then come back here.";
    let open = forms::action(
        k,
        "coming-up-settings",
        "Open System Settings",
        Kind::Fill,
        true,
        true,
    )
    .label("Open System Settings: Calendars")
    .on_press_with(|_: &mut App, act| act.open_url(SETTINGS_PAGE));
    let says = words(says, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0);
    forms::tile(k, vec![addons::tile_line(says, vec![open])])
}

fn listed(app: &App, cx: &Cx, k: &Tokens, events: &[&Event]) -> V {
    let (shown, more) = events.split_at(events.len().min(SHOWN));
    let mut content: Vec<V> = (shown.iter().enumerate())
        .map(|(i, event)| line(app, k, i, event))
        .collect();
    if !more.is_empty() {
        let says = format!("{} more in the next 24 hours", more.len());
        content.push(addons::small(k, &says));
    }
    if app.state.bots.len() > 1
        && let Some(bot) = preparer(app)
    {
        let bots: Vec<(&str, &str)> = (app.state.bots.iter())
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();
        content.push(jobs::bot_choice(
            app,
            cx,
            k,
            "today:prepare-bot",
            ("Prepare me with", "The bot that prepares you"),
            &bots,
            &bot.id,
            |app, v| v.clone_into(&mut app.coming_up.bot),
        ));
    }
    forms::tile(k, content)
}

fn line(app: &App, k: &Tokens, i: usize, event: &Event) -> V {
    let now = event.start <= app.now && !event.all_day;
    let mut at = when(&app.zone, event, app.now);
    if !event.calendar.is_empty() {
        at = format!("{at} · {}", event.calendar);
    }
    let at = addons::small(k, &at).max_lines(2);
    let mut under = vec![if now { at.color(k.fg) } else { at }];
    if !event.place.is_empty() {
        under.push(addons::small(k, &event.place).max_lines(2));
    }
    let name = words(title(event), SIZE_UI, LEADING, k.fg)
        .weight(500)
        .max_lines(2);
    let this = event.clone();
    let press = forms::action(
        k,
        format!("coming-up-prepare-{i}"),
        "Prepare me",
        Kind::Fill,
        true,
        app.connected(),
    )
    .label(format!("Prepare me: {}", title(event)))
    .on_press_with(move |app: &mut App, act| prepare(app, act, &this));
    addons::tile_line(forms::named(name, under).w(0.0).grow(1.0), vec![press])
        .key(format!("coming-up-{i}"))
}

/// The calendars of this Mac, through EventKit.
#[cfg(target_os = "macos")]
mod system {
    use super::{Event, Reading, Source};
    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{Bool, NSObjectProtocol};
    use objc2::{msg_send, sel};
    use objc2_event_kit::{
        EKAuthorizationStatus, EKEntityType, EKEvent, EKEventStatus, EKEventStore,
        EKEventStoreChangedNotification, EKParticipantStatus,
    };
    use objc2_foundation::{
        NSArray, NSBundle, NSDate, NSError, NSNotification, NSNotificationCenter, NSString,
    };
    use std::ptr::NonNull;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, OnceLock};

    struct Job {
        from: i64,
        to: i64,
        ask: bool,
        done: Box<dyn FnOnce(Reading) + Send>,
    }

    /// One thread, begun with the first reading, has the store: EventKit wants one that lives
    /// long, and macOS may keep a reading waiting until the person has answered.
    pub struct Mac {
        changed: Arc<dyn Fn() + Send + Sync>,
        jobs: OnceLock<Sender<Job>>,
    }

    impl Mac {
        pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Mac {
            Mac {
                changed: Arc::new(changed),
                jobs: OnceLock::new(),
            }
        }
    }

    impl Source for Mac {
        fn read(&self, from: i64, to: i64, ask: bool, done: Box<dyn FnOnce(Reading) + Send>) {
            let jobs = self.jobs.get_or_init(|| {
                let (jobs, todo) = channel();
                let changed = self.changed.clone();
                std::thread::spawn(move || work(&todo, &changed));
                jobs
            });
            let _ = jobs.send(Job {
                from,
                to,
                ask,
                done,
            });
        }
    }

    fn work(todo: &Receiver<Job>, changed: &Arc<dyn Fn() + Send + Sync>) {
        let mut store = None;
        for job in todo {
            let reading = autoreleasepool(|_| {
                if let Err(instead) = allowed(job.ask) {
                    // One made before the person allowed it stays empty.
                    store = None;
                    return instead;
                }
                let store = store.get_or_insert_with(|| {
                    watch(changed);
                    // SAFETY: `new` takes nothing.
                    unsafe { EKEventStore::new() }
                });
                events(store, job.from, job.to)
            });
            (job.done)(reading);
        }
    }

    /// Whether the calendars may be read, else what there is to say. Asks only when `ask`.
    fn allowed(ask: bool) -> Result<(), Reading> {
        let says_why = NSString::from_str("NSCalendarsFullAccessUsageDescription");
        if (NSBundle::mainBundle().objectForInfoDictionaryKey(&says_why)).is_none() {
            return Err(Reading::NoApp);
        }
        // SAFETY: a class method that takes one of the framework's own constants.
        let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
        let unasked = status == EKAuthorizationStatus::NotDetermined;
        if status == EKAuthorizationStatus::FullAccess {
            Ok(())
        } else if unasked && !ask {
            Err(Reading::Unasked)
        } else if (unasked || status == EKAuthorizationStatus::WriteOnly) && ask && granted() {
            Ok(())
        } else {
            Err(Reading::Refused)
        }
    }

    /// macOS asks the person; waits for the answer.
    fn granted() -> bool {
        let (tell, told) = channel();
        let answer = RcBlock::new(move |yes: Bool, _: *mut NSError| {
            let _ = tell.send(yes.as_bool());
        });
        let answer = RcBlock::as_ptr(&answer);
        // SAFETY: `new` takes nothing.
        let store = unsafe { EKEventStore::new() };
        if store.respondsToSelector(sel!(requestFullAccessToEventsWithCompletion:)) {
            // SAFETY: the block is valid for the call, and EventKit copies it.
            unsafe { store.requestFullAccessToEventsWithCompletion(answer) };
        } else {
            // SAFETY: as above; the one call that macOS 13 has.
            #[allow(deprecated)]
            unsafe {
                store.requestAccessToEntityType_completion(EKEntityType::Event, answer);
            }
        }
        told.recv().unwrap_or(false)
    }

    fn watch(changed: &Arc<dyn Fn() + Send + Sync>) {
        static WATCHED: OnceLock<()> = OnceLock::new();
        if WATCHED.set(()).is_err() {
            return;
        }
        let changed = changed.clone();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| changed());
        // SAFETY: the name is a constant of the framework; the block is valid, holds nothing but
        // what may go to another thread, and is kept by the centre.
        let _ = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(EKEventStoreChangedNotification),
                None,
                None,
                &block,
            )
        };
    }

    fn events(store: &EKEventStore, from: i64, to: i64) -> Reading {
        // SAFETY: plain reads of a store that this thread alone has, with objects made here. What
        // may be nil, whatever the header says, is taken as an `Option`.
        unsafe {
            if (store.calendarsForEntityType(EKEntityType::Event)).is_empty() {
                return Reading::NoCalendar;
            }
            let span = store.predicateForEventsWithStartDate_endDate_calendars(
                &date(from),
                &date(to),
                None,
            );
            let found: Option<Retained<NSArray<EKEvent>>> =
                msg_send![store, eventsMatchingPredicate: &*span];
            Reading::Events(found.map_or_else(Vec::new, |all| {
                all.iter().filter_map(|e| event(&e)).collect()
            }))
        }
    }

    fn event(event: &EKEvent) -> Option<Event> {
        // SAFETY: as in `events`.
        unsafe {
            let start: Option<Retained<NSDate>> = msg_send![event, startDate];
            let end: Option<Retained<NSDate>> = msg_send![event, endDate];
            let title: Option<Retained<NSString>> = msg_send![event, title];
            let declined = event.attendees().is_some_and(|all| {
                all.iter().any(|who| {
                    who.isCurrentUser() && who.participantStatus() == EKParticipantStatus::Declined
                })
            });
            let text =
                |s: Option<Retained<NSString>>| s.map_or_else(String::new, |s| s.to_string());
            Some(Event {
                title: text(title),
                place: text(event.location()),
                calendar: text(event.calendar().map(|c| c.title())),
                start: ms(&*start?),
                end: ms(&*end?),
                all_day: event.isAllDay(),
                off: declined || event.status() == EKEventStatus::Canceled,
            })
        }
    }

    fn date(ms: i64) -> Retained<NSDate> {
        NSDate::dateWithTimeIntervalSince1970(ms as f64 / 1000.0)
    }

    fn ms(date: &NSDate) -> i64 {
        (date.timeIntervalSince1970() * 1000.0) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::times::Fixed;

    #[test]
    fn what_is_over_declined_or_far_off_is_left_out_and_the_rest_is_in_order() {
        let at = |day, hour, minute| Fixed(120).ms(2026, 11, day, hour, minute);
        let event = |title: &str, start, end| Event {
            title: title.to_owned(),
            start,
            end,
            ..Event::default()
        };
        let all_day = |title: &str, start, end| Event {
            all_day: true,
            ..event(title, start, end)
        };
        let now = at(30, 21, 45);
        let midnight = at(30, 0, 0);
        let events = [
            all_day("tomorrow", midnight + DAY, midnight + 2 * DAY - 1000),
            event("late tomorrow", at(30, 21, 44) + DAY, at(30, 22, 0) + DAY),
            event("too late", now + DAY, now + DAY + 1),
            event("past", at(30, 9, 0), now),
            all_day("yesterday", midnight - DAY, midnight - 1000),
            all_day("a week", midnight - 3 * DAY, midnight + 3 * DAY),
            event("tonight", at(30, 23, 30), at(30, 23, 45)),
            Event {
                off: true,
                ..event("declined", at(30, 22, 0), at(30, 23, 0))
            },
            event("a moment", now, now),
            event("since yesterday", at(29, 22, 0), at(30, 22, 0)),
            event("early", at(30, 8, 0) + DAY, at(30, 9, 0) + DAY),
        ];
        let titles: Vec<&str> = (coming(&events, now, &Zone::Fixed(120)).iter())
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                "since yesterday",
                "a moment",
                "tonight",
                "a week",
                "early",
                "late tomorrow",
                "tomorrow"
            ]
        );
    }
}
