//! What a routine did not do, with what the person can do about it: a run that did not happen, as
//! Today and the routine say it, and the files that came while it worked.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::times::{Calendar, day_time};
use crate::tokens::*;
use proto::routines::Miss;
use serde_json::json;
use weft::{El, col, row, wrap_row};

type V = El<App>;

/// What is said before a routine is made that is not run late.
pub const TOLD: &str = "If a time is missed, Bate tells you and does not run it later.";

/// What did not happen, when and why.
pub fn says(miss: &Miss, cal: &impl Calendar, now: i64) -> String {
    let due = day_time(cal, miss.due_ms as i64, now);
    let why = miss.why.says();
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
    let run = (!ran_since).then_some((
        "Run now",
        if main { Kind::Primary } else { Kind::Fill },
        "run_routine",
    ));
    let dismiss = ("Dismiss", "dismiss_missed_run");
    let answers = (run, dismiss);
    notice(
        app,
        k,
        id,
        (bot, routine),
        ("Missed", &said),
        answers,
        keys,
        list,
    )
}

/// The files that came into a routine's folder while it worked: a run on them, or none.
pub fn held_files(
    app: &App,
    k: &Tokens,
    id: &str,
    of: (&str, &str),
    count: usize,
    keys: &str,
    list: &str,
) -> V {
    let (said, run) = match count {
        1 => ("1 file came while it worked.".to_owned(), "Run on it"),
        n => (format!("{n} files came while it worked."), "Run on them"),
    };
    let answers = (
        Some((run, Kind::Fill, "run_held_files")),
        ("Ignore", "dismiss_held_files"),
    );
    notice(app, k, id, of, ("Waiting", &said), answers, keys, list)
}

/// A command behind a button, with the button's words.
type Run = (&'static str, Kind, &'static str);

#[expect(clippy::too_many_arguments, reason = "two callers, all plain")]
fn notice(
    app: &App,
    k: &Tokens,
    id: &str,
    (bot, routine): (&str, &str),
    (word, said): (&str, &str),
    (run, dismiss): (Option<Run>, (&str, &'static str)),
    keys: &str,
    list: &str,
) -> V {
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
    let mut under = vec![crate::addons::small(k, said).color(k.fg)];
    // Why the last press did not run it.
    if let Some(why) = (saves.output(&key))
        .and_then(|out| out["skipped"].as_str())
        .and_then(|why| crate::routines::skip_why(Some(why), None))
    {
        under.push(crate::addons::small(k, &format!("Not run: {why}")));
    }
    if let Some(why) = saves.error(&key) {
        under.push(forms::error(k, why));
    }
    let mut answers = wrap_row().gap(SPACE_2);
    if let Some((shown, kind, command)) = run {
        answers = answers.child(button("run", shown, kind, command));
    }
    let badge = row().child(crate::routines::badge(k, word, false));
    col()
        .key(id.to_owned())
        .gap(PART_GAP)
        .child(forms::named(badge, under))
        .child(answers.child(button("dismiss", dismiss.0, Kind::Fill, dismiss.1)))
}
