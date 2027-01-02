//! The page Week ahead: when each routine of every bot runs in the next seven days (`list_week`).
//! A press opens the routines of its bot, where it is changed; nothing is changed here.

use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::dots::Dotted;
use crate::forms::{self, Kind};
use crate::pages;
use crate::resource::Resource;
use crate::times::{self, Calendar};
use crate::tokens::*;
use crate::view::avatar;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::motion::Motion;
use weft::{Align, Cursor, Cx, El, Role, col, row};

type V = El<App>;

const LISTED: &str = "week:list";

/// So many routines at one minute are worth a word.
const CROWD: usize = 3;
/// How strong a routine is that will not run.
const PAUSED: f32 = 0.5;

/// A routine on a day, or one that waits for something else than a time.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    bot: String,
    name: String,
    paused: bool,
    #[serde(default)]
    at_ms: i64,
    /// Its last run of the day, when one line stands for many.
    last_ms: Option<i64>,
    times: Option<u32>,
    every_min: Option<u32>,
    /// What it waits for: `bot`, `watch`, `webhook` or `chat`.
    #[serde(default)]
    on: String,
    after: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Day {
    at: i64,
    lines: Vec<Line>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    days: Vec<Day>,
    waiting: Vec<Line>,
    more: bool,
}

fn resource() -> Resource {
    let events = &["routines_changed", "bots_changed"];
    Resource::new(LISTED, "list_week", json!({}), events)
}

pub fn enter(app: &mut App) -> Vec<String> {
    app.state.watch(resource())
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Week ahead"),
        pages::line(k, "When your bots' routines run."),
        Vec::new(),
        None,
    );
    col().grow(1.0).h(0.0).child(header).child(forms::page(
        "week-page",
        THREAD_W,
        body(app, k).pad_xy(0.0, SPACE_2),
    ))
}

fn body(app: &App, k: &Tokens) -> V {
    // What is listed from before stays under it.
    let failed = app.state.pages.error(LISTED).map(|why| {
        let again = forms::action(k, "week-retry", "Try again", Kind::Fill, true, true)
            .on_press(|app: &mut App| app.watch(resource()));
        col()
            .gap(SPACE_3)
            .child(forms::error(k, why))
            .child(row().child(again))
    });
    let page = col().gap(SPACE_5).children(failed);
    let Some(listed) = app.state.pages.value::<Listed>(LISTED) else {
        let loading = app.state.pages.loading(LISTED);
        return page.children(loading.then(|| forms::loading(app, k, LISTED)).flatten());
    };
    if listed.waiting.is_empty() && listed.days.iter().all(|day| day.lines.is_empty()) {
        return page.child(controls::empty(
            k,
            "week-empty",
            Dotted::Note,
            "No bot has a routine that runs in the next seven days.",
        ));
    }
    let days = (listed.days.iter().enumerate()).map(|(i, day)| of_day(app, k, i, day));
    page.children(days)
        .children((!listed.waiting.is_empty()).then(|| {
            let rows = (listed.waiting.iter().enumerate())
                .map(|(i, line)| routine(app, k, format!("week-waits-{i}"), None, line));
            let card = card(k, rows.collect());
            forms::section(k, "week-waits", "Started by something else", card)
        }))
        .children((listed.more).then(|| forms::note(k, "There are more runs than are shown here.")))
}

fn card(k: &Tokens, rows: Vec<V>) -> V {
    // The rows' own corners and room are inside the card's.
    col()
        .pad(SPACE_2)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .hover_group()
        .children(rows)
}

fn of_day(app: &App, k: &Tokens, i: usize, day: &Day) -> V {
    let date = app.zone.date(day.at, false);
    let title = format!("{}, {date}", times::day(&app.zone, day.at, app.now));
    let heading = (row().gap(SPACE_3).align(Align::Center))
        .child(forms::heading(k, &title))
        .children(crowd(&day.lines).map(|(at, many)| {
            let says = format!("{many} start together at {}", times::clock(&app.zone, at));
            words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
        }));
    let rows: Vec<V> = (day.lines.iter().enumerate())
        .map(|(n, line)| {
            let clock = |ms| times::clock(&app.zone, ms);
            let when = match line.last_ms {
                Some(last) => format!("{} to {}", clock(line.at_ms), clock(last)),
                None => clock(line.at_ms),
            };
            routine(app, k, format!("week-{i}-{n}"), Some(when), line)
        })
        .collect();
    let content = match rows.is_empty() {
        true => words("No runs.", SIZE_UI, LEADING, k.fg_muted),
        false => card(k, rows),
    };
    col()
        .key(format!("week-day-{i}"))
        .gap(SPACE_2)
        .child(heading)
        .child(content)
}

/// The minute at which the most routines start together, when that is a crowd.
fn crowd(lines: &[Line]) -> Option<(i64, usize)> {
    let start: Vec<i64> = (lines.iter())
        .filter(|line| !line.paused)
        .map(|line| line.at_ms)
        .collect();
    // In order of time already.
    (start.chunk_by(|a, b| a == b))
        .map(|same| (same[0], same.len()))
        .filter(|(_, many)| *many >= CROWD)
        .max_by_key(|(at, many)| (*many, -at))
}

/// How often one runs that has one line for the day, or what starts one that has no time.
fn how(app: &App, line: &Line) -> Option<String> {
    Some(match (line.every_min, line.times, line.on.as_str()) {
        (Some(every), _, _) if every % 60 == 0 => match every / 60 {
            1 => "Every hour".to_owned(),
            hours => format!("Every {hours} hours"),
        },
        (Some(every), _, _) => format!("Every {every} minutes"),
        (None, Some(times), _) => format!("{times} times"),
        (None, None, "bot") => {
            let id = line.after.as_deref()?;
            let bot = app.state.bots.iter().find(|bot| bot.id == id);
            format!("After {}", bot.map_or("another bot", |bot| &bot.name))
        }
        (None, None, "watch") => "When something it watches changes".to_owned(),
        (None, None, "webhook") => "When another app calls it".to_owned(),
        (None, None, "chat") => "When you ask for it in a chat".to_owned(),
        _ => return None,
    })
}

fn routine(app: &App, k: &Tokens, key: String, when: Option<String>, line: &Line) -> V {
    let bot = app.state.bots.iter().find(|bot| bot.id == line.bot);
    let bot_name = bot.map_or(line.bot.as_str(), |bot| bot.name.as_str());
    let mut under = vec![bot_name.to_owned()];
    under.extend(how(app, line));
    under.extend(line.paused.then(|| "Paused".to_owned()));
    let under = under.join(", ");
    let said = match &when {
        Some(when) => format!("{when}: {}, {under}", line.name),
        None => format!("{}, {under}", line.name),
    };
    let id = line.bot.clone();
    row()
        .key(key)
        .role(Role::Button)
        .label(said)
        .gap(SPACE_2)
        .pad(SPACE_2)
        .radius(RADIUS_L - SPACE_2)
        .hover_fill(k.bg_hover)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Start)
        .on_press(move |app: &mut App| {
            app.open(&id);
            app.go(Screen::Routines);
        })
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Start)
                .grow(1.0)
                .w(0.0)
                .opacity(if line.paused { PAUSED } else { 1.0 })
                .children(bot.map(|bot| avatar(bot, AVATAR, k)))
                .child(
                    col()
                        .gap(NAME_GAP)
                        .w(0.0)
                        .grow(1.0)
                        .child(
                            words(&line.name, SIZE_UI, LEADING, k.fg)
                                .max_lines(1)
                                .tooltip_when_cut(),
                        )
                        .child(words(under, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
                )
                .children(when.map(|when| {
                    words(when, SIZE_UI, LEADING, k.fg)
                        .tabular_nums()
                        .shrink(0.0)
                })),
        )
}

/// What the made-up service says, for pictures and tests.
pub fn made_up(now: i64) -> Value {
    const HOUR: i64 = 3_600_000;
    let today = now - now.rem_euclid(24 * HOUR);
    let line = |bot: &str, name: &str, at: i64, more: Value| {
        let mut line = json!({"bot": bot, "routine": "r1", "name": name, "atMs": at,
            "paused": false});
        for (key, value) in more.as_object().into_iter().flatten() {
            line[key] = value.clone();
        }
        line
    };
    let days: Vec<Value> = (0..7)
        .map(|i| {
            let start = today + i * 24 * HOUR;
            let lines = match i {
                3 => Vec::new(),
                _ => {
                    let mut lines = vec![
                        line(
                            "b2",
                            "Watch the build",
                            start,
                            json!({"lastMs": start + 24 * HOUR - 300_000, "times": 288, "everyMin": 5}),
                        ),
                        line("b1", "Morning brief", start + 8 * HOUR, json!({})),
                        line("b2", "Read the mail", start + 8 * HOUR, json!({})),
                        line("b3", "Prices of the week", start + 8 * HOUR, json!({})),
                        line(
                            "b1",
                            "Water the garden",
                            start + 19 * HOUR,
                            json!({"paused": true}),
                        ),
                    ];
                    lines.truncate(if i % 2 == 0 { 5 } else { 2 });
                    lines
                }
            };
            json!({"at": start, "lines": lines})
        })
        .collect();
    json!({"days": days, "more": false, "waiting": [
        line("b3", "Check the work", 0, json!({"on": "bot", "after": "b1"})),
        line("b1", "New order", 0, json!({"on": "webhook"})),
    ]})
}
