//! The arrow beside Send and what it sets: messages of the person's own that wait until a time
//! they chose ("Timed messages" in `PROTOCOL.md`). The ones of the open conversation stand over the
//! message box, each with its time; a press on the time moves it, and the buttons send it now or
//! take it back into the box. One that was too late to go by itself is also on Today.
//!
//! The list is a watched resource under [`KEY`], as the later turns are (`later.rs`).

use crate::addons;
use crate::app::App;
use crate::chat::{self, Item};
use crate::controls::{self, Kind, Tip, words};
use crate::dialog;
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::resource::Resource;
use crate::times::{self, Calendar};
use crate::today::whose;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Align, Cx, El, MenuItem, Role, col, row, text};
use weft_kit::{
    CalendarLabels, DatePickerModel, DateTimeField, DateTimeValue, DateValue, TimeLabels, TimeValue,
};

type V = El<App>;

/// Where the open conversation's timed messages are kept (`State::pages`).
pub const KEY: &str = "chat:timed";
/// Where the outcome of moving one or sending it now is kept: a refusal shows under the list.
pub const CHANGE: &str = "chat:timed:change";
/// The arrow beside Send, and the menu of its times.
pub const ARROW: &str = "send-later";
/// The date and time of the dialog.
pub const FIELD: &str = "send-later-time";
/// The button of the dialog that sets the time.
pub const SET: &str = "send-later-set";

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// How far ahead the service takes one.
const MOST_AHEAD: i64 = 30 * DAY;
/// The list is as high as this many messages and a half at most, and scrolls.
const SHOWN: f32 = 4.5;

/// What the window holds of them besides what the service said.
#[derive(Default)]
pub struct Page {
    /// The bot and the conversation the watch is for.
    watching: Option<(String, String)>,
    /// The dialog of a time of the person's own.
    choosing: Option<Choosing>,
}

struct Choosing {
    /// The message that moves; none for the one in the box.
    moved: Option<i64>,
    time: DatePickerModel<DateTimeValue>,
}

/// One message, as `list_timed` says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timed {
    pub id: i64,
    pub due_ms: i64,
    pub text: String,
    pub nonce: String,
    /// It was too late to send it unasked: it waits for the person.
    pub asks: bool,
}

#[derive(Deserialize)]
struct Listed {
    timed: Vec<Timed>,
}

/// When a message goes: at a time of the clock, wherever the Mac is then, or at an instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Clock(String),
    At(i64),
}

impl When {
    /// Adds the time to the fields of a request.
    fn put(&self, fields: &mut Value) {
        match self {
            When::Clock(at) => fields["at"] = json!(at),
            When::At(ms) => fields["atMs"] = json!(ms),
        }
    }
}

/// Watches the list of the conversation that is open (see [`crate::later::follow`]).
pub fn follow(app: &mut App) {
    let Some(open) = app.state.open.as_ref() else {
        return;
    };
    let Some(conversation) = open.conversation.clone() else {
        return;
    };
    let wanted = (open.bot.clone(), conversation);
    if app.send_later.watching.as_ref() == Some(&wanted) && app.state.pages.is_watched(KEY) {
        return;
    }
    app.state.unwatch(KEY);
    let fields = json!({"bot": wanted.0, "conversation": wanted.1});
    app.send_later.watching = Some(wanted);
    app.watch(Resource::new(KEY, "list_timed", fields, &["timed_changed"]));
}

/// Another conversation is about to be shown: nothing of this one shows in it.
pub fn leave(app: &mut App) {
    app.state.unwatch(KEY);
    app.send_later = Page::default();
}

/// The messages of the open conversation, in the order they go.
pub fn listed(pages: &crate::resource::Pages) -> Vec<Timed> {
    (pages.value::<Listed>(KEY)).map_or_else(Vec::new, |l| l.timed)
}

/// What is in the message box can be sent later.
fn ready(app: &App) -> bool {
    app.can_send() && app.editing.is_none()
}

/// The times that are offered, each with its words, soonest first. `limit`: when the limit of the
/// plan starts over, if that is known.
pub fn offers(zone: &crate::zone::Zone, now: i64, limit: Option<i64>) -> Vec<(String, When)> {
    let today = zone.iso_date(now);
    // A day of 23 or 25 hours is still over a day and a half after it began.
    let tomorrow = zone.iso_date(times::midnight(zone, now) + 36 * HOUR);
    let mut out = vec![("In an hour".to_owned(), When::At(now + HOUR))];
    if zone.hour(now) < 22 {
        let tonight = When::Clock(format!("{today}T22:00"));
        out.push(("Tonight at 22:00".to_owned(), tonight));
    }
    let morning = When::Clock(format!("{tomorrow}T08:00"));
    out.push(("Tomorrow at 8:00".to_owned(), morning));
    if let Some(end) = limit.filter(|end| *end > now) {
        // A minute late, as the later turns are: the clocks differ.
        let words = format!("When the limit starts over: {}", day_time(zone, end, now));
        out.push((words, When::At(end + MINUTE)));
    }
    out
}

/// When the plan's limit that stopped the last turn of the conversation starts over.
fn limit_of(app: &App) -> Option<i64> {
    let ended = (app.state.items.iter().rev()).find_map(|item| match item {
        Item::Ended { plan_limit, .. } => Some(plan_limit.as_ref()),
        _ => None,
    });
    Some(ended??.resets_at?.saturating_mul(1000))
}

/// The menu of the times for the message `moved`, or for the one in the box, under `anchor`.
fn menu(app: &App, cx: &Cx, anchor: String, moved: Option<i64>) -> V {
    let mut items: Vec<MenuItem<App>> = offers(&app.zone, app.now, limit_of(app))
        .into_iter()
        .map(|(says, when)| {
            MenuItem::new(says).on_press(move |app: &mut App| set(app, moved, &when))
        })
        .collect();
    items.push(MenuItem::new("Choose a time…").on_press(move |app: &mut App| choose(app, moved)));
    let key = anchor.clone();
    weft::menu(
        cx,
        format!("{anchor}-menu"),
        anchor,
        items,
        move |app: &mut App| app.forms.set_open(&key, false),
    )
}

/// The person chose when `moved`, or what is in the message box, goes.
fn set(app: &mut App, moved: Option<i64>, when: &When) {
    match moved {
        Some(id) => {
            let mut fields = json!({});
            when.put(&mut fields);
            change(app, "move_timed", id, fields);
        }
        None if ready(app) => {
            let message = app.message();
            let nonce = app.nonce();
            let agent =
                (app.bot()).is_some_and(|b| b.agent.as_ref().is_some_and(|a| !a.is_empty()));
            let mut fields = json!({"text": message, "nonce": nonce});
            if app.plan_mode && !agent {
                fields["mode"] = json!("plan");
            }
            when.put(&mut fields);
            let requests = app.state.send_later(fields);
            if !requests.is_empty() {
                app.message_went(requests);
            }
        }
        None => {}
    }
}

/// Asks the service to change the message `id` of the open conversation.
fn change(app: &mut App, command: &str, id: i64, mut fields: Value) {
    let Some(open) = app.state.open.as_ref() else {
        return;
    };
    fields["bot"] = json!(open.bot);
    fields["timed"] = json!(id);
    app.run(CHANGE, command, fields, &[KEY]);
}

fn take_back(app: &mut App, id: i64) {
    let found = listed(&app.state.pages).into_iter().find(|t| t.id == id);
    if let Some(timed) = found {
        let requests = app
            .state
            .take_back_timed(timed.id, &timed.nonce, &timed.text);
        app.send_all(requests);
    }
}

/// Opens the dialog, at the time the message has or at the next full hour.
fn choose(app: &mut App, moved: Option<i64>) {
    let has = (listed(&app.state.pages).iter())
        .find(|t| Some(t.id) == moved && t.due_ms > app.now)
        .map(|t| t.due_ms);
    let at = has.unwrap_or(app.now + HOUR - app.now.rem_euclid(HOUR));
    app.send_later.choosing = Some(Choosing {
        moved,
        time: DatePickerModel::new(value_of(app, at)),
    });
}

fn value_of(app: &App, ms: i64) -> DateTimeValue {
    let date = DateValue::parse_iso(&app.zone.iso_date(ms)).expect("a date as it writes one");
    let minutes = app.zone.minutes(ms);
    let time = TimeValue::new((minutes / 60) as u8, (minutes % 60) as u8, 0);
    DateTimeValue::new(date, time)
}

fn model(app: &mut App) -> &mut DatePickerModel<DateTimeValue> {
    &mut (app.send_later.choosing.as_mut())
        .expect("the field is only in the dialog")
        .time
}

/// Whether the dialog is open over the window.
pub fn is_choosing(app: &App) -> bool {
    app.send_later.choosing.is_some()
}

fn labels() -> (CalendarLabels, TimeLabels) {
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let calendar = CalendarLabels::new(months, ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"])
        .navigation("Previous month", "Next month")
        .year_navigation("Previous year", "Next year")
        .year_page_navigation("Earlier years", "Later years")
        .calendar("Open the calendar")
        .segment_names("Year", "Month", "Day");
    let time = TimeLabels::default()
        .segment_names("Hour", "Minute", "Second", "Half of the day")
        .time("Time");
    (calendar, time)
}

/// The dialog of a time of the person's own, when it is open.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(choosing) = &app.send_later.choosing else {
        return Vec::new();
    };
    let close = |app: &mut App| app.send_later.choosing = None;
    let chosen = choosing.time.value();
    let (date, time) = (chosen.date, chosen.time);
    let at = app.zone.local_ms(
        date.year,
        date.month.into(),
        date.day.into(),
        time.hour.into(),
        time.minute.into(),
    );
    let wrong = if at <= app.now {
        Some("That time has passed.")
    } else if at > app.now + MOST_AHEAD {
        Some("A message can wait for 30 days at most.")
    } else {
        None
    };
    let bounds = (value_of(app, app.now), value_of(app, app.now + MOST_AHEAD));
    let (calendar, clock) = labels();
    let field = controls::kit_cx(k.scheme, |cx| {
        DateTimeField::new(FIELD, "When it goes", chosen)
            .bind(&choosing.time, model)
            .bounds(Some(bounds.0), Some(bounds.1))
            .today(bounds.0.date)
            .labels(&calendar)
            .time_labels(&clock)
            .build(cx)
    });
    let under = match wrong {
        Some(why) => forms::error(k, why),
        None => words(
            "It goes at this time where your Mac is then.",
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ),
    };
    let moved = choosing.moved;
    let go = move |app: &mut App| {
        app.send_later.choosing = None;
        let when = When::Clock(format!(
            "{}T{:02}:{:02}",
            date.to_iso(),
            time.hour,
            time.minute
        ));
        set(app, moved, &when);
    };
    let verb = match moved {
        Some(_) => "Change the time",
        None => "Send later",
    };
    let actions = row()
        .gap(SPACE_2)
        .child(
            forms::action(k, "send-later-cancel", "Cancel", Kind::Fill, false, true)
                .on_press(close),
        )
        .child(forms::action(k, SET, verb, Kind::Primary, false, wrong.is_none()).on_press(go));
    let ask = dialog::Ask {
        key: "send-later-choose".to_owned(),
        title: "When should it go?".to_owned(),
        body: col().gap(PART_GAP).child(field).child(under),
        error: None,
        actions,
        focus: None,
    };
    dialog::dialog(k, cx, ask, close).into()
}

/// Send with the arrow that sends later at its end: one pill in two parts.
pub fn beside(app: &App, cx: &Cx, k: &Tokens, send: V) -> V {
    let off_the_record = (app.open_conversation_meta()).is_some_and(|c| c.ephemeral);
    if off_the_record {
        return send;
    }
    let enabled = ready(app);
    let open = enabled && app.forms.is_open(ARROW);
    const ROUND: f32 = FIELD_H / 2.0;
    let arrow = controls::icon_of(
        k,
        ARROW,
        "Send later",
        Glyph::ChevronDown,
        Kind::Primary,
        false,
        !enabled,
    )
    .w(CONTROL_H_SMALL)
    .radius_corners([RADIUS_S, ROUND, ROUND, RADIUS_S])
    .expanded(open)
    .on_press(|app: &mut App| app.forms.toggle(ARROW));
    row()
        .shrink(0.0)
        .gap(SPACE_0)
        .child(send.radius_corners([ROUND, RADIUS_S, RADIUS_S, ROUND]))
        .child(arrow)
        .children(open.then(|| {
            menu(app, cx, ARROW.to_owned(), None)
                .placement(weft::Placement::default().cross(weft::Cross::End))
        }))
}

/// The messages that wait in the open conversation, and why one could not be changed.
pub fn chips(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let timed = listed(&app.state.pages);
    let failure = forms::failure(app, k, CHANGE);
    if timed.is_empty() && failure.is_none() {
        return None;
    }
    const CHIP_H: f32 = CONTROL_H_SMALL + 2.0 * SPACE_0;
    let list = (!timed.is_empty()).then(|| {
        col()
            .key("timed")
            .role(Role::Group)
            .label("Messages sent later")
            .shrink(0.0)
            .max_h(SHOWN * (CHIP_H + SPACE_1))
            .scroll_y()
            .gap(SPACE_1)
            .children(timed.iter().map(|t| chip(app, cx, k, t)))
    });
    Some(
        col()
            .shrink(0.0)
            .pad_xy(0.0, SPACE_1)
            .children(list)
            .children(failure),
    )
}

/// The day and the time, also of a day for which [`times::day_time`] says the date alone.
fn day_time(zone: &crate::zone::Zone, ms: i64, now: i64) -> String {
    format!("{} {}", times::day(zone, ms, now), times::clock(zone, ms))
}

/// What a message says in one line, and how many files go with it.
fn said(message: &str) -> (String, usize) {
    let (typed, files) = chat::listed_files(message);
    let line = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    match files.first() {
        Some(first) if line.is_empty() => (name(first), files.len()),
        _ => (line, files.len()),
    }
}

fn chip(app: &App, cx: &Cx, k: &Tokens, t: &Timed) -> V {
    let id = t.id;
    let (line, files) = said(&t.text);
    let when = day_time(&app.zone, t.due_ms, app.now);
    let anchor = format!("timed-when-{id}");
    let open = app.forms.is_open(&anchor);
    let toggled = anchor.clone();
    let time = controls::ghost(
        k,
        anchor.clone(),
        &format!("Change the time, {when}: {line}"),
        &when,
        false,
    )
    .tip("Change the time")
    .expanded(open)
    .on_press(move |app: &mut App| app.forms.toggle(&toggled));
    let button = |name: &str, label: &str, glyph: Glyph| {
        controls::icon(k, format!("timed-{name}-{id}"), label, glyph, true, false)
            .label(format!("{label}: {line}"))
    };
    row()
        .key(format!("timed-{id}"))
        .gap(SPACE_1)
        .align(Align::Center)
        .shrink(0.0)
        .pad(SPACE_0)
        // The corner of the buttons in it, with the room round them.
        .radius(RADIUS_M + SPACE_0)
        .fill(k.fill())
        .child(time)
        .children(open.then(|| menu(app, cx, anchor, Some(id))))
        .children((t.asks).then(|| controls::tag(k, "Not sent", weft_kit::Tone::Warning)))
        .child(
            text(&line)
                .max_lines(1)
                .w(0.0)
                .grow(1.0)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg),
        )
        .children((files > 0).then(|| {
            row()
                .shrink(0.0)
                .gap(SPACE_0)
                .align(Align::Center)
                .child(sign(Glyph::Paperclip, SIZE_SMALL, k.fg_muted))
                .child(words(files.to_string(), SIZE_SMALL, LEADING, k.fg_muted))
        }))
        .child(
            row()
                .shrink(0.0)
                .child(
                    button("now", "Send now", Glyph::ArrowUp)
                        .on_press(move |app: &mut App| change(app, "send_timed", id, json!({}))),
                )
                .child(
                    button("back", "Take back into the message box", Glyph::Pencil)
                        .on_press(move |app: &mut App| take_back(app, id)),
                ),
        )
}

/// A message that was too late to go by itself, as `list_today` says it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unsent {
    id: i64,
    bot: String,
    conversation: String,
    due_ms: i64,
    text: String,
}

/// The cards of Today for the messages that wait for the person. `main`: whether the page's main
/// button is still free.
pub fn cards(app: &App, k: &Tokens, all: &[Unsent], main: &mut bool) -> Vec<V> {
    (all.iter())
        .map(|one| {
            let saves = &app.state.pages.saves;
            let key = format!("today:unsent:{}", one.id);
            let kind = match std::mem::take(main) {
                true => Kind::Primary,
                false => Kind::Fill,
            };
            let (line, _) = said(&one.text);
            let when = day_time(&app.zone, one.due_ms, app.now);
            let fields = json!({"bot": one.bot, "timed": one.id});
            let free = !saves.busy(&key);
            let run = key.clone();
            let send = forms::action(
                k,
                format!("today-unsent-send-{}", one.id),
                "Send now",
                kind,
                true,
                free,
            )
            .on_press(move |app: &mut App| {
                app.run(&run, "send_timed", fields.clone(), &[crate::today::LISTED]);
            });
            let (bot, conversation) = (one.bot.clone(), one.conversation.clone());
            let open = forms::action(
                k,
                format!("today-unsent-open-{}", one.id),
                "Open",
                Kind::Fill,
                true,
                true,
            )
            .on_press(move |app: &mut App| app.open_conversation(&bot, &conversation));
            let why = format!("It was for {when}, more than 12 hours ago.");
            let mut under = vec![addons::small(k, &why)];
            under.extend(saves.error(&key).map(|e| addons::small_error(k, e)));
            let said = words(line, SIZE_UI, LEADING, k.fg).max_lines(3);
            let head = whose(app, k, &one.bot, "A message you wanted to send later")
                .child(controls::tag(k, "Not sent", weft_kit::Tone::Warning));
            let body =
                addons::tile_line(forms::named(said, under).w(0.0).grow(1.0), vec![send, open]);
            forms::tile(k, vec![head, body]).key(format!("today-unsent-{}", one.id))
        })
        .collect()
}
