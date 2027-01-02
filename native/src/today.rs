//! Today: the first screen when bots exist. What waits for the person, what the bots are doing
//! (`activity`), the next events of their calendar (`coming_up`), then, as the service says them
//! (`list_attention`, `list_today`), the day's Brief, the runs since last evening and what the day
//! has cost, and every past Brief.

use crate::activity;
use crate::addons;
use crate::app::{App, COMPOSER, Screen};
use crate::ask;
use crate::attention::{self, AttentionItem};
use crate::bot_settings_usage::{Tally, cost_text, token_count};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::helpers;
use crate::notes;
use crate::palette::PAUSE;
use crate::resource::Resource;
use crate::routines::{self, Run};
use crate::study;
use crate::times::Calendar;
use crate::tokens::*;
use crate::undelivered::{self, Undelivered};
use crate::view::avatar;
use proto::brief::{ActionStatus, BriefCard};
use proto::risk::RiskCategory;
use proto::routines::Miss;
use serde::Deserialize;
use serde_json::json;
use std::cell::Cell;
use weft::{Align, Cx, Edges, El, Justify, col, row};

type V = El<App>;

/// Kept on every screen: the sidebar and the Dock count what waits.
pub const LISTED: &str = "day:list";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Now,
    /// Every Brief there was.
    Briefs,
}

#[derive(Debug, Default)]
pub struct Page {
    pub tab: Tab,
    day: Day,
    /// The bots whose past briefs were asked for, while `Tab::Briefs` is shown.
    pub briefs_of: Option<Vec<String>>,
    /// What of the day waits for the person, and the replies it was counted from.
    waits: Cell<Option<(Read, usize)>>,
}

/// Which replies there were: a newer one, or one forgotten, makes another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    taken: u64,
    day: bool,
    notes: bool,
}

/// The local day that was last asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Day {
    day_start: i64,
    /// 18:00 of the day before: runs from here on are listed.
    since: i64,
}

#[derive(Debug, Deserialize)]
struct Listed {
    briefs: Vec<BriefCard>,
    runs: Vec<Ran>,
    spend: Vec<Spend>,
    #[serde(default)]
    missed: Vec<Missed>,
    #[serde(default)]
    undelivered: Vec<Undelivered>,
}

impl Listed {
    fn waits(&self) -> usize {
        self.briefs.iter().filter(|c| undecided(c)).count()
            + self.missed.len()
            + undelivered::cards(&self.undelivered).len()
    }
}

/// A routine that did not run and is not yet answered.
#[derive(Debug, Deserialize)]
struct Missed {
    bot: String,
    routine: String,
    name: String,
    miss: Miss,
}

#[derive(Debug, Deserialize)]
struct Ran {
    bot: String,
    routine: String,
    /// None once the routine is removed.
    name: Option<String>,
    run: Run,
    /// The routine's own token limit stopped the run and still holds.
    #[serde(default, rename = "atLimit")]
    at_limit: bool,
}

#[derive(Debug, Deserialize)]
struct Spend {
    bot: String,
    input: u64,
    cached: u64,
    output: u64,
    cents: u64,
    /// How many of its requests have no known price.
    #[serde(default)]
    unpriced: u64,
}

fn day_of(app: &App) -> Day {
    let day_start = app.zone.midnight(app.now);
    let yesterday = app.zone.iso_date(day_start - 1);
    let mut parts = yesterday.splitn(3, '-').map(|p| p.parse().unwrap_or(0));
    let (year, month, day) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    Day {
        day_start,
        since: app.zone.local_ms(year, month as u32, day as u32, 18, 0),
    }
}

fn resource(day: Day) -> Resource {
    Resource::new(
        LISTED,
        "list_today",
        json!({"sinceMs": day.since, "dayStartMs": day.day_start}),
        &[
            "brief_changed",
            "routines_changed",
            "bots_changed",
            "outbox_changed",
        ],
    )
}

/// The screen is shown: what it needs is asked for.
pub fn enter(app: &mut App) -> Vec<String> {
    app.today = Page {
        day: day_of(app),
        ..Page::default()
    };
    let mut lines = app.state.watch(resource(app.today.day));
    lines.extend(app.state.watch(notes::resource()));
    lines.extend(app.state.watch(crate::jobs::resource()));
    lines.extend(study::enter(app));
    crate::coming_up::again(app);
    lines
}

/// What is added up or listed by the day it is, on other pages.
const BY_DAY: &[&str] = &["list_week", "list_usage", "get_usage"];

/// The first time, a new local day, and a changed time zone ask about their own times. Run after
/// every line taken in, and once a minute by each window.
pub fn follow(app: &mut App) {
    let day = day_of(app);
    if day != app.today.day {
        if app.today.day == Day::default() {
            app.watch(notes::resource());
        }
        app.today.day = day;
        app.watch(resource(day));
        let lines = app.state.ask_again(BY_DAY);
        app.send_all(lines);
    }
}

/// Another bot's past briefs are asked for too. Run after every line taken in.
pub fn after_lines(app: &mut App) {
    follow(app);
    if app.screen != crate::app::Screen::Today {
        return;
    }
    activity::forget_stops(app);
    if app.today.tab == Tab::Briefs {
        activity::watch_briefs(app);
    }
}

pub fn show(app: &mut App, tab: Tab) {
    app.today.tab = tab;
    if tab == Tab::Briefs {
        activity::watch_briefs(app);
    } else {
        app.state.unwatch(activity::BRIEFS);
        app.today.briefs_of = None;
        crate::coming_up::again(app);
    }
}

/// How many things wait for the person, as "Needs you" lists them: the count of the sidebar and
/// of the Dock. The day's lists are read as the page reads them, once for each reply.
pub fn waiting(app: &App) -> usize {
    let pages = &app.state.pages;
    let read = Read {
        taken: pages.taken(),
        day: pages.get(LISTED).is_some(),
        notes: notes::listed(app),
    };
    let day = match app.today.waits.get() {
        Some((of, count)) if of == read => count,
        _ => {
            let listed = pages.value::<Listed>(LISTED);
            let count = listed.map_or(0, |l| l.waits()) + notes::count(app);
            app.today.waits.set(Some((read, count)));
            count
        }
    };
    (app.state.attention.as_deref()).map_or(0, attention::needs_count) + day
}

/// What the last Pause all or Resume all did, a sentence each, as far as it is still so: a bot
/// changed since, here or in another window, is not spoken of. Nothing until one was answered.
pub fn pause_report(app: &App) -> Vec<String> {
    let Some(out) = app.state.pages.saves.output(PAUSE) else {
        return Vec::new();
    };
    let mut says = Vec::new();
    let pausing = out.get("paused").is_some();
    let (verb, past, did) = if pausing {
        ("pause", "Paused", "paused")
    } else if out.get("resumed").is_some() {
        ("resume", "Resumed", "resumed")
    } else {
        return says;
    };
    let listed = |key: &str| out[key].as_array().into_iter().flatten();
    let bot = |id: &str| app.state.bots.iter().find(|b| b.id == id);
    // Whether the bot `id` is there and, as `paused` says, paused or not.
    let stands = |id: &str, paused: bool| bot(id).is_some_and(|b| b.paused == paused);
    let failed: Vec<(&str, &str)> = listed("failed")
        .filter_map(|f| Some((f["bot"].as_str()?, f["message"].as_str()?)))
        .collect();
    let kept: Vec<&str> = listed("kept").filter_map(|b| b.as_str()).collect();
    let done = (listed(did).filter_map(|b| b.as_str()))
        .filter(|b| stands(b, pausing))
        .count();
    if done > 0 {
        says.push(format!("{past} {}.", addons::counted(done, "bot", "bots")));
    } else if listed(did).next().is_none()
        && failed.is_empty()
        && (app.state.bots.iter()).all(|b| b.paused == pausing || kept.contains(&b.id.as_str()))
    {
        says.push(format!("No bot was left to {verb}."));
    }
    says.extend(
        (failed.iter())
            .filter(|(b, _)| stands(b, !pausing))
            .map(|(b, why)| format!("Could not {verb} {}: {why}", bot_name(app, b))),
    );
    let kept: Vec<&str> = (kept.into_iter())
        .filter(|b| stands(b, true))
        .map(|b| bot_name(app, b))
        .collect();
    if let [one] = kept.as_slice() {
        says.push(format!("{one} stays paused: paused on its own."));
    } else if !kept.is_empty() {
        says.push(format!(
            "{} stay paused: paused on their own.",
            kept.join(", ")
        ));
    }
    says
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let header = crate::pages::header(
        app,
        cx,
        k,
        crate::pages::page_title(k, "Today"),
        crate::pages::line(k, "What needs you, and what your bots are doing."),
        vec![crate::controls::segments(
            k,
            weft_kit::Segmented::new("today-tab", "What Today shows", ["Now", "Past briefs"])
                .selected(Some(usize::from(app.today.tab == Tab::Briefs)))
                .on_select(|app: &mut App, _, at| {
                    show(app, if at == 0 { Tab::Now } else { Tab::Briefs })
                }),
        )],
        None,
    );
    if app.today.tab == Tab::Briefs {
        let past = activity::past_briefs(cx, app, k).pad_xy(0.0, SPACE_2);
        return col().grow(1.0).h(0.0).child(header).child(forms::page(
            "today-past",
            THREAD_W,
            past,
        ));
    }
    let mut content = sections(cx, app, k).pad_xy(0.0, SPACE_2);
    if app.state.pages.error(LISTED).is_some() {
        content = content.child(row().child(
            forms::action(k, "today-retry", "Try again", Kind::Fill, true, true).on_press(
                |app: &mut App| {
                    let day = app.today.day;
                    app.state.unwatch("day:");
                    app.watch(resource(day));
                    app.watch(notes::resource());
                },
            ),
        ));
    }
    col()
        .grow(1.0)
        .h(0.0)
        .child(header)
        .child(forms::page("today-page", THREAD_W, content))
}

fn sections(cx: &Cx, app: &App, k: &Tokens) -> V {
    if app.state.bots.is_empty() {
        return forms::note(k, "No bots yet. Make one with ⌘N.");
    }
    let mut page = col()
        .gap(SPACE_5)
        .children(crate::first_run::sign_in_offer(app, k).map(|offer| row().child(offer)));
    if let Some(why) = app.state.pages.error(LISTED) {
        page = page.child(forms::error(k, why));
    }
    // A group's rows touch; the cards and tiles of this page are apart.
    let group = |id: &str, title: &str, rows: Vec<V>| {
        forms::section(k, id, title, col().gap(SPACE_2).children(rows))
    };
    let day = app.today.day.day_start;
    // What the bots do now is known on its own, whatever came of the day's list.
    let read = app.state.pages.value::<Listed>(LISTED);
    // What waits for the person comes first, in one list, then what the bots do and what there
    // is to read. A part with nothing in it has no heading: what it would say is a line at the end.
    let mut nothing = Vec::new();
    let waiting = needs_you(cx, app, k, read.as_ref());
    if waiting.is_empty() {
        if app.state.attention.is_some() && read.is_some() {
            nothing.push(quiet(k, "Nothing is waiting for you."));
        }
    } else {
        page = page.child(forms::counted_section(
            k,
            "today-needs",
            "Needs you",
            waiting.len(),
            col().gap(SPACE_2).children(waiting),
        ));
    }
    page = page
        .children(activity::groups(cx, app, k))
        .children(crate::coming_up::view(app, cx, k));
    let at_work = |i: &attention::AttentionItem| i.busy;
    if app
        .state
        .attention
        .as_deref()
        .is_some_and(|all| !all.iter().any(at_work))
    {
        nothing.push(quiet(k, "No bot is working."));
    }
    let Some(listed) = &read else {
        return page.children(forms::loading(app, k, LISTED));
    };
    let read = briefs(cx, app, k, listed);
    if !read.is_empty() {
        page = page.child(group("today-brief", "Briefs", read));
    }
    nothing.extend(no_brief(listed, day).map(|says| quiet(k, &says)));
    // No bot has done anything yet: what one could is offered, under what waits for the person.
    if listed.briefs.is_empty() && listed.runs.is_empty() {
        page = page.children(crate::jobs::view(app, cx, k, None));
    }
    let changes = notes::done(app, k, day);
    if !changes.is_empty() {
        page = page.child(group("today-notes", "Note changes", changes));
    }
    if listed.runs.is_empty() {
        nothing.push(quiet(k, "No runs since 6 pm yesterday."));
    } else {
        page = page.child(group(
            "today-runs",
            "Overnight and scheduled runs",
            runs(app, cx, k, listed),
        ));
    }
    if listed.spend.is_empty() {
        nothing.push(quiet(k, "Nothing spent today."));
    } else {
        page = page.child(group("today-spend", "Today's spend", spend(app, k, listed)));
    }
    if !nothing.is_empty() {
        page = page.child(col().key("today-quiet").gap(SPACE_1).children(nothing));
    }
    page.child(
        row().child(
            forms::action(k, "today-week", "Week ahead", Kind::Fill, true, true)
                .on_press(|app: &mut App| app.go(Screen::Week)),
        ),
    )
    .children(crate::coming_up::offer(app, k))
}

fn missed(app: &App, k: &Tokens, listed: &Listed, main: &mut bool) -> Vec<V> {
    (listed.missed.iter())
        .map(|m| {
            let ran_since = listed.runs.iter().any(|r| {
                (r.bot == m.bot && r.routine == m.routine)
                    && r.run.at_ms as u64 > m.miss.due_ms
                    && matches!(r.run.outcome.as_str(), "done" | "sent" | "silent")
            });
            let id = format!("today-missed-{}-{}", m.bot, m.routine);
            let answer = crate::missed::block(
                app,
                k,
                &id,
                (&m.bot, &m.routine),
                &m.miss,
                ran_since,
                !ran_since && std::mem::take(main),
                "today:missed",
                LISTED,
            );
            forms::tile(k, vec![whose(app, k, &m.bot, &m.name), answer]).key(format!("{id}-tile"))
        })
        .collect()
}

pub(crate) fn quiet(k: &Tokens, says: &str) -> V {
    words(says, SIZE_UI, LEADING, k.fg_muted)
}

/// Whether something on the card is still to be decided.
fn undecided(card: &BriefCard) -> bool {
    (card.actions.iter()).any(|a| a.status == ActionStatus::Pending)
}

/// The cards with nothing left to decide: today's, and the older ones that were decided today.
fn briefs(cx: &Cx, app: &App, k: &Tokens, listed: &Listed) -> Vec<V> {
    (listed.briefs.iter())
        .filter(|c| !undecided(c))
        .map(|c| study::offer(cx, app, k, c, false))
        .collect()
}

/// What there is to say when today brought no brief.
fn no_brief(listed: &Listed, day: i64) -> Option<String> {
    if listed.briefs.iter().any(|c| c.at_ms as i64 >= day) {
        return None;
    }
    let mut silent: Vec<&str> = (listed.runs.iter())
        .filter(|r| r.run.at_ms >= day && r.run.outcome == "silent")
        .filter_map(|r| r.name.as_deref())
        .collect();
    silent.sort_unstable();
    silent.dedup();
    Some(match silent.is_empty() {
        true => "No brief yet today.".to_owned(),
        false => format!("{} ran and found nothing to report.", silent.join(", ")),
    })
}

fn bot_name<'a>(app: &'a App, id: &'a str) -> &'a str {
    (app.state.bots.iter())
        .find(|b| b.id == id)
        .map_or(id, |b| b.name.as_str())
}

/// The bot's avatar and name, then `says`.
pub(crate) fn whose(app: &App, k: &Tokens, id: &str, says: &str) -> V {
    let mut line = row().gap(SPACE_2).align(Align::Center);
    if let Some(bot) = app.state.bots.iter().find(|b| b.id == id) {
        line = line.child(avatar(bot, AVATAR, k));
    }
    line.child(words(bot_name(app, id), SIZE_UI, LEADING, k.fg).weight(500))
        .child(
            words(says, SIZE_UI, LEADING, k.fg_muted)
                .max_lines(1)
                .w(0.0)
                .grow(1.0),
        )
}

/// What waits for the person, in one list: the approvals turns wait for, the cards with a decision
/// to make, the changes of notes, what did not reach a chat, and the runs that did not happen. Only the first thing to decide
/// has the main button, so that the page says what is next.
fn needs_you(cx: &Cx, app: &App, k: &Tokens, listed: Option<&Listed>) -> Vec<V> {
    let mut out = Vec::new();
    let mut main = true;
    for item in app.state.attention.iter().flatten() {
        if item.questions.is_empty() {
            continue;
        }
        out.push(asked(cx, app, k, item, &mut main));
    }
    let Some(listed) = listed else {
        return out;
    };
    out.extend(
        (listed.briefs.iter())
            .filter(|c| undecided(c))
            .map(|c| study::offer(cx, app, k, c, std::mem::take(&mut main))),
    );
    out.extend(notes::waiting(app, k, app.today.day.day_start, &mut main));
    out.extend(undelivered::view(app, k, &listed.undelivered, &mut main));
    out.extend(missed(app, k, listed, &mut main));
    out
}

/// The questions of one conversation, answered where they stand, in the shape of a Brief card: the
/// bot, the way to the conversation, what is asked, and the helpers of the turn that waits.
fn asked(cx: &Cx, app: &App, k: &Tokens, item: &AttentionItem, main: &mut bool) -> V {
    let risk = attention::risk_category(item);
    let title = match item.title.as_str() {
        "" => "Untitled",
        title => title,
    };
    let (bot, conversation) = (item.bot.clone(), item.conversation.clone());
    let head = whose(app, k, &item.bot, title)
        .children(risk.map(|category| {
            let tone = match category {
                RiskCategory::Payment | RiskCategory::Delete => weft_kit::Tone::Danger,
                RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => {
                    weft_kit::Tone::Warning
                }
            };
            controls::tag(k, category.label(), tone)
                .key(format!("today-risk-{}", item.conversation))
        }))
        .child(addons::small(k, &attention::ago(item.at_ms, app.now)).shrink(0.0))
        .child(
            forms::action(
                k,
                format!("open-{}", item.conversation),
                "Open",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &conversation);
                act.focus(COMPOSER);
            }),
        );
    let by = (!item.asked_by.is_empty())
        .then(|| addons::small(k, &format!("Working for {}", item.asked_by.join(", "))));
    let mut content = vec![forms::named(head, by.into_iter().collect())];
    let at = Some((item.bot.clone(), item.conversation.clone()));
    // The tile is the card's box: the question adds no inset.
    content.extend((item.questions.iter()).map(|q| {
        ask::card(cx, app, q, at.clone(), false, std::mem::take(main), k).pad_edges(Edges::all(0.0))
    }));
    if item.busy && !item.agents.is_empty() {
        content.push(helpers::lines(app, cx, item, &item.conversation, k));
    }
    forms::tile(k, content)
        .fill(ask::wash(risk, k))
        .key(format!("today-ask-{}", item.conversation))
}

/// Every run of the night and the day in one card, a line or two each.
fn runs(app: &App, cx: &Cx, k: &Tokens, listed: &Listed) -> Vec<V> {
    let mut rows: Vec<&Ran> = listed.runs.iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.run.at_ms));
    let day = app.today.day.day_start;
    let mut seen = std::collections::HashSet::new();
    let mut running = std::collections::HashSet::new();
    for ran in &rows {
        if ran.run.in_flight() {
            running.insert((ran.bot.as_str(), ran.routine.as_str()));
        }
    }
    let mut out = Vec::new();
    let mut heading = "";
    for (i, ran) in rows.into_iter().enumerate() {
        let now = if ran.run.at_ms < day {
            "Overnight"
        } else {
            "Today"
        };
        if now != heading {
            heading = now;
            out.push(words(heading, SIZE_SMALL, LEADING_SMALL, k.fg_muted).pad_xy(0.0, SPACE_1));
        }
        let routine = (ran.bot.as_str(), ran.routine.as_str());
        let newest = seen.insert(routine);
        let listed = newest && ran.name.is_some();
        let again = listed && !running.contains(&routine);
        let limit = listed && ran.at_limit;
        out.push(run_row(app, cx, k, i, ran, again, limit));
    }
    vec![forms::tile(k, vec![col().gap(SPACE_0).children(out)])]
}

/// A run that the routine's own limit stopped offers to change the limit: running it again would
/// be stopped the same way.
fn run_row(app: &App, cx: &Cx, k: &Tokens, i: usize, ran: &Ran, again: bool, limit: bool) -> V {
    let run = &ran.run;
    let name = ran.name.as_deref().unwrap_or("A removed routine");
    let when = crate::times::day_time(&app.zone, run.at_ms, app.now);
    // What needs a look has a badge; a run that went as it should says so in quiet words.
    let well = routines::went_well(run) || run.in_flight();
    let state = if well {
        words(run.word(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
    } else {
        routines::outcome_badge(k, run)
    };
    let mut title = row().gap(SPACE_2).align(Align::Center);
    if let Some(bot) = app.state.bots.iter().find(|b| b.id == ran.bot) {
        title = title.child(avatar(bot, AVATAR, k));
    }
    let mut title = title
        .child(
            words(bot_name(app, &ran.bot), SIZE_UI, LEADING, k.fg)
                .weight(500)
                .max_lines(1)
                .w(RUN_BOT_W),
        )
        .child(words(name, SIZE_UI, LEADING, k.fg_muted).w(0.0).grow(1.0));
    let when = words(&when, SIZE_SMALL, LEADING_SMALL, k.fg_muted);
    let mut under: Vec<V> = Vec::new();
    if crate::view::column_room(app, cx) < RUN_ONE_LINE_W {
        under.push(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .children([when, state]),
        );
    } else {
        title = title
            .child(when.w(CONTROL_W_SHORT))
            .child(row().w(CONTROL_W_SHORT).child(state));
    }
    // Under the name, as the lines of the bots at work are.
    let indented = |line: V| {
        line.pad_edges(Edges {
            left: AVATAR + SPACE_2,
            ..Edges::all(0.0)
        })
    };
    under.extend(routines::reason_line(k, run));
    under.extend(
        [run.why_skipped(), run.note(&app.zone, app.now)]
            .into_iter()
            .flatten()
            .map(|says| addons::small(k, &says)),
    );
    let mut button = None;
    if limit {
        let bot = ran.bot.clone();
        let id = format!("today-limit-{bot}-{}", ran.routine);
        button = Some(
            forms::action(k, id, "Change limit", Kind::Fill, false, true).on_press(
                move |app: &mut App| {
                    app.open(&bot);
                    app.go(Screen::Routines);
                },
            ),
        );
    } else if again {
        let (bot, routine) = (ran.bot.clone(), ran.routine.clone());
        let key = format!("today:again:{bot}:{routine}");
        let saves = &app.state.pages.saves;
        let id = format!("today-again-{bot}-{routine}");
        let skipped = saves
            .output(&key)
            .and_then(|out| out["skipped"].as_str())
            .and_then(|why| routines::skip_why(Some(why), None));
        // What the press came to keeps the button in sight.
        let answered = skipped.is_some() || saves.error(&key).is_some() || saves.busy(&key);
        if let Some(why) = skipped {
            under.push(addons::small(k, &format!("Not run: {why}")));
        }
        if let Some(why) = saves.error(&key) {
            under.push(forms::error(k, why));
        }
        let press = forms::action(k, id, "Run again", Kind::Fill, false, !saves.busy(&key))
            .on_press(move |app: &mut App| {
                if !app.state.pages.saves.busy(&key) {
                    let fields = json!({"bot": bot, "routineId": routine});
                    app.run(&key, "run_routine", fields, &[LISTED]);
                }
            });
        // For a run that went well it shows when its row is reached, by pointer or by keyboard.
        button = Some(if well && !answered {
            press.show_on_hover()
        } else {
            press
        });
    }
    row()
        .key(format!("today-run-{i}"))
        .align(Align::Center)
        .gap(SPACE_3)
        .pad_xy(0.0, SPACE_2)
        .child(
            forms::named(title, under.into_iter().map(indented).collect())
                .w(0.0)
                .grow(1.0),
        )
        .child(
            row()
                .w(RUN_AGAIN_W)
                .min_h(CONTROL_H_SMALL)
                .shrink(0.0)
                .justify(Justify::End)
                .children(button),
        )
}

/// The columns of a run's line: the bot's name, and the place of "Run again", kept on every line
/// so that the columns before it stand under one another and the lines are equally high.
const RUN_BOT_W: f32 = AVATAR * 4.0;
const RUN_AGAIN_W: f32 = CONTROL_W_SHORT;
/// The room the page needs for all of it on one line: the card's own, every column and the gaps
/// between them, with as much for the routine's name as for the time. With less, the time and the
/// result go under the name.
const RUN_ONE_LINE_W: f32 = 2.0 * SPACE_4
    + AVATAR
    + RUN_BOT_W
    + 3.0 * CONTROL_W_SHORT
    + 4.0 * SPACE_2
    + SPACE_3
    + RUN_AGAIN_W;

fn spend(app: &App, k: &Tokens, listed: &Listed) -> Vec<V> {
    let line = |name: &str, says: String, (cents, unpriced): (u64, u64)| {
        row()
            .gap(SPACE_3)
            .align(Align::Center)
            .child(words(name, SIZE_UI, LEADING, k.fg))
            .child(words(&says, SIZE_UI, LEADING, k.fg_muted).w(0.0).grow(1.0))
            .child(words(cost_text(cents, unpriced), SIZE_UI, LEADING, k.fg))
    };
    let mut content: Vec<V> = (listed.spend.iter())
        .map(|s| {
            let used = token_count(&Tally {
                input: s.input,
                cached: s.cached,
                output: s.output,
                unreported: 0,
            });
            // A server that says nothing of tokens.
            let used = match s.input + s.output {
                0 => "Not counted".to_owned(),
                _ => used,
            };
            line(bot_name(app, &s.bot), used, (s.cents, s.unpriced))
        })
        .collect();
    if listed.spend.len() > 1 {
        let total = |of: fn(&Spend) -> u64| listed.spend.iter().map(of).sum();
        let all = (total(|s| s.cents), total(|s| s.unpriced));
        content.push(line("All bots", String::new(), all));
    }
    let note = addons::small(
        k,
        "An estimate from published prices. A plan and a model on this Mac charge nothing per use.",
    );
    let more = forms::action(k, "today-usage", "Other days", Kind::Fill, true, true)
        .label("Usage of other days")
        .on_press(|app: &mut App| app.go(Screen::Usage));
    vec![forms::tile(
        k,
        vec![
            col().gap(SPACE_2).children(content),
            note,
            row().child(more),
        ],
    )]
}
