//! A routine that did not run, as Today and the routine say it, with what the person can do.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::times::{Calendar, day_time};
use crate::tokens::*;
use proto::routines::{Miss, MissWhy};
use serde_json::json;
use weft::{El, col, row, wrap_row};

type V = El<App>;

/// What is said before a routine is made that is not run late.
pub const TOLD: &str = "If a time is missed, Bate tells you and does not run it later.";

pub fn because(why: MissWhy) -> &'static str {
    match why {
        MissWhy::Asleep => "This Mac was asleep, or its clock was set forward.",
        MissWhy::NotRunning => "Bate was not running.",
        MissWhy::Paused => "The bot was paused.",
        MissWhy::Limit => "The bot had reached its token limit.",
        MissWhy::SpendCap => "The bot had reached its daily spend cap.",
        MissWhy::Busy => "The bot was busy.",
        MissWhy::SignedOut => "A connector needed a sign-in.",
        MissWhy::Backoff => "It was held back after failed runs.",
        MissWhy::Precheck => "Its check could not run.",
        MissWhy::Ended => "The routine reached its end first.",
    }
}

/// What did not happen, when and why.
pub fn says(miss: &Miss, cal: &impl Calendar, now: i64) -> String {
    let due = day_time(cal, miss.due_ms as i64, now);
    let why = because(miss.why);
    let mut said = match miss.count {
        0 | 1 => format!("Did not run. It was due: {due}. {why}"),
        n => format!("Did not run {n} times. The last was due: {due}. {why}"),
    };
    if miss.waiting {
        said.push_str(" It runs once as soon as nothing holds it back.");
    }
    said
}

/// The words, and Run now (not once it has run since) and Dismiss. `keys` is where what the service answers is kept, one
/// for each place that shows the buttons; `list` is read again after either. `main`: Run now is the
/// main button of the page.
#[expect(clippy::too_many_arguments, reason = "one caller each, all plain")]
pub fn block(
    app: &App,
    k: &Tokens,
    id: &str,
    (bot, routine): (&str, &str),
    miss: &Miss,
    ran_since: bool,
    main: bool,
    keys: &str,
    list: &str,
) -> V {
    let mut said = says(miss, &app.zone, app.now);
    if ran_since {
        said.push_str(" It has run since.");
    }
    let saves = &app.state.pages.saves;
    let key = format!("{keys}:{bot}:{routine}");
    let button = |name: &str, shown: &str, kind: Kind, command: &'static str| {
        let (key, list) = (key.clone(), list.to_owned());
        let fields = json!({"bot": bot, "routineId": routine});
        forms::action(
            k,
            format!("{id}-{name}"),
            shown,
            kind,
            true,
            !saves.busy(&key),
        )
        .on_press(move |app: &mut App| {
            if !app.state.pages.saves.busy(&key) {
                app.run(&key, command, fields.clone(), &[&list]);
            }
        })
    };
    // Something to look at: it is marked, and said in the page's own ink.
    let mut block = col()
        .key(id.to_owned())
        .gap(SPACE_1)
        .child(row().child(crate::routines::badge(k, "Missed", false)))
        .child(crate::addons::small(k, &said).color(k.fg));
    // Why the last press did not run it.
    if let Some(why) = (saves.output(&key))
        .and_then(|out| out["skipped"].as_str())
        .and_then(|why| crate::routines::skip_why(Some(why), None))
    {
        block = block.child(crate::addons::small(k, &format!("Not run: {why}")));
    }
    if let Some(why) = saves.error(&key) {
        block = block.child(forms::error(k, why));
    }
    let mut answers = wrap_row().gap(SPACE_2);
    if !ran_since {
        answers = answers.child(button(
            "run",
            "Run now",
            if main { Kind::Primary } else { Kind::Fill },
            "run_routine",
        ));
    }
    block.child(answers.child(button(
        "dismiss",
        "Dismiss",
        Kind::Fill,
        "dismiss_missed_run",
    )))
}
