//! Today: the first screen when bots exist. The day's Brief, what waits for the person, the runs
//! since last evening and what the day has cost, all as the service says them (`list_today`).

use crate::addons;
use crate::app::App;
use crate::ask;
use crate::bot_settings_usage::{Tally, cost_text, token_count};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::notes;
use crate::palette::PAUSE;
use crate::resource::Resource;
use crate::routines::{self, Run};
use crate::study;
use crate::times::Calendar;
use crate::tokens::*;
use crate::view::avatar;
use proto::brief::{ActionStatus, BriefCard};
use proto::routines::Miss;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, Cx, Edges, El, Justify, col, el, row};

type V = El<App>;

const LISTED: &str = "today:list";

/// The local day the screen last asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Page {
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

fn day_of(app: &App) -> Page {
    let day_start = app.zone.midnight(app.now);
    let yesterday = app.zone.iso_date(day_start - 1);
    let mut parts = yesterday.splitn(3, '-').map(|p| p.parse().unwrap_or(0));
    let (year, month, day) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    Page {
        day_start,
        since: app.zone.local_ms(year, month as u32, day as u32, 18, 0),
    }
}

fn resource(page: Page) -> Resource {
    Resource::new(
        LISTED,
        "list_today",
        json!({"sinceMs": page.since, "dayStartMs": page.day_start}),
        &["brief_changed", "routines_changed", "bots_changed"],
    )
}

/// The screen is shown: what it needs is asked for.
pub fn enter(app: &mut App) -> Vec<String> {
    app.today = day_of(app);
    let mut lines = app.state.watch(resource(app.today));
    lines.extend(app.state.watch(notes::resource()));
    lines.extend(app.state.watch(crate::jobs::resource()));
    lines.extend(study::enter(app));
    lines
}

/// A new local day, or a changed time zone, asks about its own times. Run after every line taken
/// in, and once a minute by each window.
pub fn follow(app: &mut App) {
    if app.screen == crate::app::Screen::Today && day_of(app) != app.today {
        app.today = day_of(app);
        app.watch(resource(app.today));
    }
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
        crate::pages::title(k, "Today", None),
        Some(crate::pages::line(
            k,
            "What needs you, and what your bots did.",
        )),
        Vec::new(),
        None,
    );
    let content = match app.state.pages.value::<Listed>(LISTED) {
        Some(listed) => sections(cx, app, k, &listed),
        None => col()
            .gap(SPACE_2)
            .child(forms::loading(app, k, LISTED).unwrap_or_else(|| forms::note(k, "Loading…"))),
    };
    let mut content = content.pad_xy(0.0, SPACE_2);
    if app.state.pages.error(LISTED).is_some() {
        content = content.child(row().child(
            forms::action(k, "today-retry", "Try again", Kind::Fill, true, true).on_press(
                |app: &mut App| {
                    let page = app.today;
                    app.state.unwatch("today:");
                    app.watch(resource(page));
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

fn sections(cx: &Cx, app: &App, k: &Tokens, listed: &Listed) -> V {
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
    let day = app.today.day_start;
    // What waits for the person comes first, then what there is to read. A part with nothing in
    // it has no heading: what it would say is a line at the end.
    let mut nothing = Vec::new();
    let waiting = pending(cx, app, k, listed);
    if waiting.is_empty() {
        nothing.push(quiet(k, "Nothing is waiting for you."));
    } else {
        page = page.child(group("today-pending", "Pending decisions", waiting));
    }
    if !listed.missed.is_empty() {
        page = page.child(group("today-missed", "Did not run", missed(app, k, listed)));
    }
    match todays(cx, app, k, listed) {
        Ok(cards) => page = page.child(group("today-brief", "Today's brief", cards)),
        Err(none) => nothing.insert(0, quiet(k, &none)),
    }
    // No bot has done anything yet: what one could is offered, under what waits for the person.
    if listed.briefs.is_empty() && listed.runs.is_empty() {
        page = page.children(crate::jobs::view(app, cx, k, None));
    }
    let changes = notes::tiles(app, k, day);
    if !changes.is_empty() {
        page = page.child(group("today-notes", "Note changes", changes));
    }
    if listed.runs.is_empty() {
        nothing.push(quiet(k, "No runs since 6 pm yesterday."));
    } else {
        page = page.child(group(
            "today-runs",
            "Overnight and scheduled runs",
            runs(app, k, listed),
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
    page
}

fn missed(app: &App, k: &Tokens, listed: &Listed) -> Vec<V> {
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
                "today:missed",
                LISTED,
            );
            forms::tile(k, vec![whose(app, k, &m.bot, &m.name), answer])
                .pad_xy(SPACE_4, SPACE_3)
                .gap(SPACE_2)
        })
        .collect()
}

fn quiet(k: &Tokens, says: &str) -> V {
    words(says, SIZE_UI, LEADING, k.fg_muted)
}

/// Today's brief cards, or what there is to say where there is none.
fn todays(cx: &Cx, app: &App, k: &Tokens, listed: &Listed) -> Result<Vec<V>, String> {
    let day = app.today.day_start;
    let cards: Vec<V> = (listed.briefs.iter())
        .filter(|c| c.at_ms as i64 >= day)
        .map(|c| study::offer(cx, app, k, c))
        .collect();
    if !cards.is_empty() {
        return Ok(cards);
    }
    let mut silent: Vec<&str> = (listed.runs.iter())
        .filter(|r| r.run.at_ms >= day && r.run.outcome == "silent")
        .filter_map(|r| r.name.as_deref())
        .collect();
    silent.sort_unstable();
    silent.dedup();
    Err(match silent.is_empty() {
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
fn whose(app: &App, k: &Tokens, id: &str, says: &str) -> V {
    let mut line = row().gap(SPACE_2).align(Align::Center);
    if let Some(bot) = app.state.bots.iter().find(|b| b.id == id) {
        line = line.child(avatar(bot, AVATAR, k));
    }
    line.child(words(bot_name(app, id), SIZE_UI, LEADING, k.fg).weight(500))
        .child(words(says, SIZE_UI, LEADING, k.fg_muted).w(0.0).grow(1.0))
}

/// How many decisions wait, then the approvals turns wait for, then the older cards that still
/// have a decision to make or made one today. Today's own cards are decided below.
fn pending(cx: &Cx, app: &App, k: &Tokens, listed: &Listed) -> Vec<V> {
    let mut out = Vec::new();
    let mut approvals = 0;
    for item in app.state.attention.iter().flatten() {
        if item.questions.is_empty() {
            continue;
        }
        approvals += item.questions.len();
        let at = Some((item.bot.clone(), item.conversation.clone()));
        let mut content = vec![whose(app, k, &item.bot, &item.title)];
        // The tile is the card's box, shaped as a Brief card: the question adds no inset.
        content.extend(
            (item.questions.iter())
                .map(|q| ask::card(cx, app, q, at.clone(), false, k).pad_edges(Edges::all(0.0))),
        );
        out.push(
            forms::tile(k, content)
                .pad_xy(SPACE_4, SPACE_3)
                .gap(SPACE_2)
                .radius(RADIUS_L)
                .key(format!("today-ask-{}", item.conversation)),
        );
    }
    let day = app.today.day_start;
    let waiting = |today_only: bool| {
        (listed.briefs.iter())
            .filter(|c| !today_only || c.at_ms as i64 >= day)
            .flat_map(|c| &c.actions)
            .filter(|a| a.status == ActionStatus::Pending)
            .count()
    };
    let actions = waiting(false);
    if actions > 0 {
        let all = addons::counted(approvals + actions, "decision waits", "decisions wait");
        // Those of today's own cards are decided in the brief below, not under this line.
        let below = waiting(true);
        let says = if below == 0 {
            format!("{all} for you.")
        } else if below == approvals + actions {
            format!("{all} for you in today's brief below.")
        } else {
            let here = approvals + actions - below;
            format!("{all} for you: {here} here, {below} in today's brief below.")
        };
        out.insert(0, quiet(k, &says));
    }
    out.extend(
        (listed.briefs.iter())
            .filter(|c| (c.at_ms as i64) < day)
            .map(|c| study::offer(cx, app, k, c)),
    );
    if let Some(says) = notes::waiting(app, day) {
        out.push(quiet(k, &says));
    }
    out
}

/// Every run of the night and the day in one card, a line or two each.
fn runs(app: &App, k: &Tokens, listed: &Listed) -> Vec<V> {
    let mut rows: Vec<&Ran> = listed.runs.iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.run.at_ms));
    let day = app.today.day_start;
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
        } else {
            out.push(el().h(1.0).shrink(0.0).fill(k.border));
        }
        let routine = (ran.bot.as_str(), ran.routine.as_str());
        let newest = seen.insert(routine);
        let again = newest && ran.name.is_some() && !running.contains(&routine);
        out.push(run_row(app, k, i, ran, again));
    }
    vec![forms::tile(k, vec![col().gap(SPACE_0).children(out)])]
}

fn run_row(app: &App, k: &Tokens, i: usize, ran: &Ran, again: bool) -> V {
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
    let title = title
        .child(
            words(bot_name(app, &ran.bot), SIZE_UI, LEADING, k.fg)
                .weight(500)
                .max_lines(1)
                .w(RUN_BOT_W),
        )
        .child(words(name, SIZE_UI, LEADING, k.fg_muted).w(0.0).grow(1.0))
        .child(words(&when, SIZE_SMALL, LEADING_SMALL, k.fg_muted).w(CONTROL_W_SHORT))
        .child(row().w(CONTROL_W_SHORT).child(state));
    let mut what = col().w(0.0).grow(1.0).gap(SPACE_0).child(title);
    what = what.children(routines::reason_line(k, run));
    what = what.children(
        [run.why_skipped(), run.note(&app.zone, app.now)]
            .into_iter()
            .flatten()
            .map(|says| addons::small(k, &says)),
    );
    let mut button = None;
    if again {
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
            what = what.child(addons::small(k, &format!("Not run: {why}")));
        }
        if let Some(why) = saves.error(&key) {
            what = what.child(forms::error(k, why));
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
        .child(what)
        .child(
            row()
                .w(RUN_AGAIN_W)
                .shrink(0.0)
                .justify(Justify::End)
                .children(button),
        )
}

/// The columns of a run's line: the bot's name, and the place of "Run again", kept on every line
/// so that the columns before it stand under one another.
const RUN_BOT_W: f32 = AVATAR * 4.0;
const RUN_AGAIN_W: f32 = CONTROL_W_SHORT;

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
    content.push(addons::small(
        k,
        "An estimate from published prices. A plan and a model on this Mac charge nothing per use.",
    ));
    vec![forms::tile(k, content)]
}
