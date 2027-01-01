//! What did not reach a chat app, as Today shows it among what needs the person: one card for each
//! bot and chat app, a line for each thing with why, **Try again** and **Dismiss**.

use crate::addons;
use crate::app::App;
use crate::controls::{self, Kind, words};
use crate::forms;
use crate::routines;
use crate::times::day_time;
use crate::today::whose;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{El, col};

type V = El<App>;

/// How many lines a card shows before the rest is folded: a chat app that was away for a night
/// does not push everything else off the page.
const SHOWN: usize = 3;

/// One thing that did not arrive, as `list_today` says it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Undelivered {
    id: i64,
    bot: String,
    channel: String,
    chat_name: Option<String>,
    /// Empty when no routine sent it.
    routine: String,
    /// The routine's name; None once it is removed.
    name: Option<String>,
    file: Option<String>,
    why: String,
    at_ms: i64,
    /// The person pressed Try again, and what came of it is not known yet.
    sending: bool,
}

impl Undelivered {
    fn what(&self) -> &str {
        match (&self.file, &self.name) {
            (Some(file), _) => file,
            (None, Some(name)) => name,
            (None, None) if self.routine.is_empty() => "A message",
            (None, None) => "From a removed routine",
        }
    }
}

/// The things of each card: a bot's for one chat app, in the order they came.
pub fn cards(all: &[Undelivered]) -> Vec<Vec<&Undelivered>> {
    let mut cards: Vec<Vec<&Undelivered>> = Vec::new();
    for one in all {
        match (cards.iter_mut()).find(|c| c[0].bot == one.bot && c[0].channel == one.channel) {
            Some(card) => card.push(one),
            None => cards.push(vec![one]),
        }
    }
    cards
}

/// The cards. `main`: whether the page's main button is still free; the first line takes it.
pub fn view(app: &App, k: &Tokens, all: &[Undelivered], main: &mut bool) -> Vec<V> {
    (cards(all).iter())
        .map(|card| {
            let first = card[0];
            let id = format!("today-undelivered-{}-{}", first.bot, first.channel);
            let head = whose(app, k, &first.bot, routines::channel_label(&first.channel))
                .child(routines::badge(k, "Not delivered", false));
            let (shown, more) = card.split_at(card.len().min(SHOWN));
            let mut content = vec![head];
            content.extend(shown.iter().map(|one| line(app, k, one, main)));
            if !more.is_empty() {
                let says = format!("{} more", more.len());
                content.push(addons::details(
                    app,
                    k,
                    &format!("{id}-more"),
                    &says,
                    vec![addons::summary_text(k, &says)],
                    || {
                        let lines = more.iter().map(|one| line(app, k, one, &mut false));
                        vec![
                            col()
                                .pad_edges(weft::Edges {
                                    top: PART_GAP,
                                    ..weft::Edges::all(0.0)
                                })
                                .gap(PART_GAP)
                                .children(lines),
                        ]
                    },
                ));
            }
            forms::tile(k, content).key(id)
        })
        .collect()
}

fn line(app: &App, k: &Tokens, one: &Undelivered, main: &mut bool) -> V {
    let saves = &app.state.pages.saves;
    let key = format!("today:undelivered:{}", one.id);
    let busy = saves.busy(&key);
    let when = day_time(&app.zone, one.at_ms, app.now);
    let to = match &one.chat_name {
        Some(chat) => format!("To {chat} · {when}"),
        None => when,
    };
    let mut under = vec![
        addons::small(k, &to),
        addons::small(k, &one.why).color(k.fg),
    ];
    // Already on its way, or gone since: the list that comes next says so.
    if let Some(failure) = saves.failure(&key)
        && !matches!(failure.code.as_str(), "busy" | "no_such_outbox")
    {
        under.push(addons::small_error(k, &failure.message));
    }
    let what = one.what();
    let button = |name: &str, shown: &str, kind: Kind, command: &'static str| {
        let (key, fields) = (key.clone(), json!({"entryId": one.id}));
        controls::action(
            k,
            format!("today-undelivered-{name}-{}", one.id),
            shown,
            kind,
            true,
            !busy && !one.sending,
        )
        .label(format!("{shown}: {what}"))
        .on_press(move |app: &mut App| {
            if !app.state.pages.saves.busy(&key) {
                // `outbox_changed` has the list read again.
                app.run(&key, command, fields.clone(), &[]);
            }
        })
    };
    let again = if one.sending {
        let id = format!("today-undelivered-retry-{}", one.id);
        controls::busy(k, id, "Trying again", true)
    } else {
        let kind = if std::mem::take(main) {
            Kind::Primary
        } else {
            Kind::Fill
        };
        button("retry", "Try again", kind, "retry_outbox")
    };
    let dismiss = button("dismiss", "Dismiss", Kind::Fill, "dismiss_outbox");
    addons::tile_line(
        // As wide as it may be: a long word breaks, and does not run under the buttons.
        forms::named(words(what, SIZE_UI, LEADING, k.fg), under)
            .w(0.0)
            .grow(1.0),
        vec![again, dismiss],
    )
    .key(format!("today-undelivered-line-{}", one.id))
}
