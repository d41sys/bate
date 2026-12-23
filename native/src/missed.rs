//! A routine that did not run, as Today and the routine say it, with what the person can do.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::times::{Calendar, day_time};
use crate::tokens::*;
use proto::routines::{Miss, MissWhy};
use serde_json::json;
use weft::{El, col, wrap_row};

type V = El<App>;

fn because(why: MissWhy) -> &'static str {
    match why {
        MissWhy::Asleep => "This Mac was asleep.",
        MissWhy::NotRunning => "Bate was not running.",
        MissWhy::Paused => "The bot was paused.",
        MissWhy::Limit => "The bot had reached its token limit.",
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
        said.push_str(" It runs once as soon as the bot can take it.");
    }
    said
}

/// The words, and Run now and Dismiss. `keys` is where what the service answers is kept, one
/// for each place that shows the buttons; `list` is read again after either.
#[expect(clippy::too_many_arguments, reason = "one caller each, all plain")]
pub fn block(
    app: &App,
    k: &Tokens,
    id: &str,
    (bot, routine): (&str, &str),
    miss: &Miss,
    ran_since: bool,
    keys: &str,
    list: &str,
) -> V {
    let mut said = says(miss, &app.zone, app.now);
    if ran_since {
        said.push_str(" It has run since.");
    }
    let saves = &app.state.pages.saves;
    let key = format!("{keys}:{bot}:{routine}");
    let button = |name: &str, shown: &str, command: &'static str| {
        let (key, list) = (key.clone(), list.to_owned());
        let fields = json!({"bot": bot, "routineId": routine});
        forms::action(
            k,
            format!("{id}-{name}"),
            shown,
            Kind::Fill,
            true,
            !saves.busy(&key),
        )
        .on_press(move |app: &mut App| {
            if !app.state.pages.saves.busy(&key) {
                app.run(&key, command, fields.clone(), &[&list]);
            }
        })
    };
    let mut block = col()
        .key(id.to_owned())
        .gap(SPACE_1)
        .child(crate::addons::small(k, &said));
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
    block.child(
        wrap_row()
            .gap(SPACE_2)
            .child(button("run", "Run now", "run_routine"))
            .child(button("dismiss", "Dismiss", "dismiss_missed_run")),
    )
}
