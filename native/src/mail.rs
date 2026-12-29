//! Messages between the open bot and other bots. A handover asked or received in the open
//! conversation has its row there ([`crate::handover`]); the rest are listed in a closed line above
//! it, "Messages with other bots, N open", each with its state, its answer, the command that
//! checks the work and a Cancel while it is not over.
//!
//! The list is a watched resource under `mail:<bot>` (`list_mail`, read again at every
//! `mail_changed`); [`follow`] keeps the watch on the open bot. A bot with no mail has no line.

use crate::addons;
use crate::app::App;
use crate::chat::Json;
use crate::chat::{Item, Shown};
use crate::controls::{self, words};
use crate::conversations;
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::reveal::{self, Piece};
use crate::routines::{badge, disclosure};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Align, El, Justify, col, rich, row, span, wrap_row};

type V = El<App>;

/// Where the open bot's mail is kept (`State::pages`); another bot's is under its own id.
const PREFIX: &str = "mail:";
/// Where the outcome of a Cancel is kept: a refusal shows under the message.
const CANCEL: &str = "mail:cancel";
/// Whether the line is open.
const OPEN: &str = "mail-open";

#[derive(Debug, Default)]
pub struct Page {
    /// What the watch asks: the bot, and the handovers its open conversation shows.
    watching: Option<Value>,
    /// The message whose Cancel was pressed last.
    cancelling: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub command: String,
    /// `asking`, `running`, `retry`, `passed`, `failed`, `not_run`; none until the worker has done.
    pub state: Option<String>,
    pub note: String,
    pub output: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Mail {
    pub seq: i64,
    pub from: String,
    pub to: String,
    pub text: String,
    /// `waiting`, `working`, `answered`.
    pub state: String,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub at_ms: i64,
    pub check: Option<Check>,
    /// The sender's call that handed the work over, and the two conversations it is between.
    pub call: Option<String>,
    pub from_conversation: Option<String>,
    pub to_conversation: Option<String>,
    /// A cancel ended it. Work that had answered before is not.
    pub cancelled: bool,
    /// It had answered when a cancel ended what was still open under it.
    pub rest_cancelled: bool,
    pub tokens: u64,
    pub unreported: bool,
    pub limit: Option<u64>,
    /// The limit can stop the worker part way: it runs on Bate's engine.
    pub stops: bool,
    /// The worker's newest call, while it works.
    pub step: Option<Doing>,
    /// The open question the work waits for, the worker's or one further down.
    pub needs: Option<Needs>,
    /// Answered, and yet this bot has a part of it still to do or at work.
    pub still: Option<String>,
    /// That part waits: nobody works on it now.
    pub still_waits: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Doing {
    pub tool: String,
    pub args: Json,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Needs {
    pub bot: String,
    pub conversation: String,
    pub title: String,
}

#[derive(Deserialize)]
struct Listed {
    mail: Vec<Mail>,
}

fn key(bot: &str) -> String {
    format!("{PREFIX}{bot}")
}

/// A message answered with a reason instead of an answer: the other bot failed, or it was cancelled.
pub fn failed(m: &Mail) -> bool {
    m.state == "answered" && m.error.as_deref().is_some_and(|e| !e.is_empty())
}

/// What the bot an answered handover names in `still` has left to do with it.
pub(crate) fn still_part(m: &Mail) -> &'static str {
    if m.still_waits {
        "has not started a part of it"
    } else {
        "still works on a part"
    }
}

/// How a handover stands, as its tag says it.
pub fn state_word(m: &Mail) -> &'static str {
    if m.cancelled {
        return "Cancelled";
    }
    if failed(m) {
        return "Failed";
    }
    match m.state.as_str() {
        "waiting" => "Queued",
        "working" if m.needs.is_some() => "Waiting for your approval",
        "working" => "Working",
        _ if m.still.is_some() => "Answered",
        _ => "Done",
    }
}

/// Whether there is anything left of the handover to cancel.
pub fn open(m: &Mail) -> bool {
    !m.cancelled && (m.state != "answered" || m.still.is_some())
}

/// How the check stands, as its line says it.
pub fn check_state(state: Option<&str>) -> &'static str {
    match state {
        Some("asking") => "Waiting for you",
        Some("running") => "Running",
        Some("retry") => "Failed, the bot tries again",
        Some("passed") => "Passed",
        Some("failed") => "Failed",
        Some("not_run") => "Not run",
        _ => "Not run yet",
    }
}

/// The first line of the check's command, cut to what the line holds.
pub fn check_line(command: &str) -> String {
    let line = command.split('\n').next().unwrap_or_default();
    if line.chars().count() > 60 {
        let cut: String = line.chars().take(59).collect();
        format!("{cut}…")
    } else {
        line.to_owned()
    }
}

/// At most `n` characters of `s`.
fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The open bot is the one the list is of: watches it with the handovers its conversation
/// shows, however old, and again only when those change.
pub fn follow(app: &mut App) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    let (mut calls, mut seqs) = (Vec::new(), Vec::new());
    for shown in &app.shown {
        match shown {
            Shown::Handover { call, .. } => calls.push(call.call.clone()),
            Shown::Item(Item::User(said)) => seqs.extend(crate::handover::carried(&said.nonce)),
            _ => {}
        }
    }
    let asks = json!({"bot": bot, "calls": calls, "seqs": seqs});
    let watched = app.state.pages.is_watched(&key(&bot));
    if app.mail.watching.as_ref() == Some(&asks) && watched {
        return;
    }
    if app
        .mail
        .watching
        .as_ref()
        .is_none_or(|w| w["bot"] != asks["bot"])
        || !watched
    {
        app.state.unwatch(PREFIX);
        app.mail.cancelling = None;
    }
    app.mail.watching = Some(asks.clone());
    app.watch(Resource::new(
        key(&bot),
        "list_mail",
        asks,
        // A card that opens or closes changes what a handover waits for.
        &["mail_changed", "bots_changed"],
    ));
}

/// The list of the open bot, as the service says it.
pub(crate) fn listed(app: &App, bot: &str) -> Option<Vec<Mail>> {
    app.state.pages.value::<Listed>(&key(bot)).map(|l| l.mail)
}

pub(crate) fn cancel(app: &mut App, bot: &str, seq: i64) {
    app.mail.cancelling = Some(seq);
    let list = key(bot);
    app.run(CANCEL, "cancel_mail", json!({"seq": seq}), &[&list]);
}

/// The text of the command with each character nobody can see drawn as its code point.
fn revealed(text: &str, k: &Tokens) -> Vec<weft::Span> {
    reveal::reveal(text)
        .into_iter()
        .map(|piece| match piece {
            Piece::Plain(text) => span(text).mono(),
            Piece::Hidden { code, .. } => span(format!("\u{2009}{code}\u{2009}"))
                .mono()
                .size(SIZE_SMALL)
                .weight(WEIGHT_STRONG)
                .color(k.warn)
                .background(k.warn_soft),
        })
        .collect()
}

/// `.check pre`: a block of code on the banner's fill, eight lines high at most.
fn pre(k: &Tokens, content: V) -> V {
    col()
        .max_h(LEADING * 8.0)
        .scroll_y()
        .shrink(0.0)
        .child(
            col()
                .pad_xy(SPACE_2, SPACE_1)
                .radius(RADIUS_M)
                .fill(k.tile_fill())
                .child(content),
        )
        .pad_xy(0.0, SPACE_1)
}

pub(crate) fn check_of(app: &App, k: &Tokens, seq: i64, c: &Check) -> V {
    let state = check_state(c.state.as_deref());
    let line = check_line(&c.command);
    let summary_ink = if c.state.as_deref() == Some("failed") {
        k.danger
    } else {
        k.fg_muted
    };
    let said = format!("Check: {line}, {state}");
    let summary = rich([
        span("Check: ".to_owned()),
        span(line).mono().background(k.tile_fill()),
        span(format!(", {state}")),
    ])
    .font_size(SIZE_SMALL)
    .line_height(LEADING)
    .color(summary_ink);
    disclosure(
        app,
        k,
        &format!("mail-check-{seq}"),
        &said,
        SPACE_1,
        vec![summary],
        || {
            let mut out = vec![pre(
                k,
                rich(revealed(&c.command, k))
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING)
                    .color(k.fg),
            )];
            if !c.note.is_empty() {
                out.push(addons::inline(k, &c.note));
            }
            if !c.output.trim().is_empty() {
                out.push(pre(k, controls::mono(&c.output, SIZE_SMALL, LEADING, k.fg)));
            }
            out
        },
        |_| {},
    )
}

/// Why the last Cancel of the message `seq` was refused.
pub(crate) fn refusal(app: &App, seq: i64) -> Option<&str> {
    (app.mail.cancelling == Some(seq))
        .then(|| app.state.pages.saves.error(CANCEL))
        .flatten()
}

/// The place of a message's Cancel.
const CANCEL_W: f32 = SPACE_6 * 2.0;

/// What the page shows above the conversation: the handovers that have no row in it, which were
/// asked in another conversation. Nothing when there are none.
pub fn banner(app: &App, k: &Tokens, bot: &str) -> Option<V> {
    let pages = &app.state.pages;
    let mut mail = listed(app, bot).unwrap_or_default();
    mail.retain(|m| !crate::handover::has_row(app, bot, m));
    let list_error = pages.error(&key(bot)).filter(|_| mail.is_empty());
    if mail.is_empty() && list_error.is_none() {
        return None;
    }
    let name = |id: &str| {
        app.state
            .bots
            .iter()
            .find(|b| b.id == id)
            .map_or("(deleted bot)", |b| b.name.as_str())
    };
    let open = mail.iter().filter(|m| self::open(m)).count();
    let said = format!(
        "Messages with other bots, {}",
        if open > 0 {
            format!("{open} open")
        } else {
            "none open".to_owned()
        }
    );
    let summary = words(said.clone(), SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG);
    let bot_id = bot.to_owned();
    let inside = || {
        let mut out = Vec::new();
        let tiles: Vec<V> = mail
            .iter()
            .map(|m| {
                let title = if m.from == bot_id {
                    format!("To {}", name(&m.to))
                } else {
                    format!("From {}", name(&m.from))
                };
                let mut what = vec![
                    wrap_row()
                        .child(words(title.clone(), SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
                        .child(words(
                            format!(", {}", conversations::when(m.at_ms, app.now, &app.zone)),
                            SIZE_UI,
                            LEADING,
                            k.fg_muted,
                        )),
                    words(cut(&m.text, 200), SIZE_UI, LEADING, k.fg),
                ];
                if let Some(c) = &m.check {
                    what.push(check_of(app, k, m.seq, c));
                }
                if let Some(still) = &m.still {
                    what.push(addons::small(k, &format!("{still} {}.", still_part(m))));
                }
                if m.state == "answered" {
                    what.push(if failed(m) {
                        addons::small_error(
                            k,
                            &format!("No answer: {}", m.error.as_deref().unwrap_or_default()),
                        )
                    } else {
                        addons::small(
                            k,
                            &format!(
                                "Answer: {}",
                                cut(m.answer.as_deref().unwrap_or_default(), 200)
                            ),
                        )
                    });
                }
                if let Some(why) = refusal(app, m.seq) {
                    what.push(addons::small_error(k, why).key(format!("mail-{}-error", m.seq)));
                }
                let mut actions = vec![badge(k, state_word(m), !failed(m) && m.needs.is_none())];
                // Cancel's place is kept on a closed message, so that the states stand in a column.
                let cancel_button = self::open(m).then(|| {
                    let (b, seq) = (bot_id.clone(), m.seq);
                    forms::action(
                        k,
                        format!("mail-{seq}-cancel"),
                        "Cancel",
                        Kind::Fill,
                        true,
                        true,
                    )
                    .label(format!("Cancel: {title}"))
                    .on_press(move |app: &mut App| cancel(app, &b, seq))
                });
                actions.push(
                    row()
                        .w(CANCEL_W)
                        .justify(Justify::End)
                        .children(cancel_button),
                );
                row()
                    .key(format!("mail-{}", m.seq))
                    .min_h(CONTROL_H)
                    .pad_xy(0.0, SPACE_2)
                    .gap(SPACE_3)
                    .align(Align::Start)
                    .child(col().w(0.0).grow(1.0).children(what))
                    .child(
                        row()
                            .gap(SPACE_2)
                            .align(Align::Center)
                            .shrink(0.0)
                            .children(actions),
                    )
            })
            .collect();
        out.push(addons::rows(tiles).pad_edges(weft::Edges {
            top: SPACE_2,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
        if let Some(why) = list_error {
            out.push(forms::error(k, why).pad_xy(0.0, SPACE_2));
        }
        out
    };
    let line = disclosure(app, k, OPEN, &said, 0.0, vec![summary], inside, |_| {});
    let lane = THREAD_W;
    // `.mail` has a margin of `--space-2` under it.
    Some(
        col()
            .key("mail-lane")
            .shrink(0.0)
            .pad_edges(weft::Edges {
                top: 0.0,
                right: 0.0,
                bottom: SPACE_2,
                left: 0.0,
            })
            .child(crate::view::column_in(
                lane,
                col()
                    .key("mail")
                    .pad_xy(SPACE_4, SPACE_3)
                    .radius(RADIUS_M)
                    .fill(k.bg_soft)
                    .child(line),
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(state: &str, error: Option<&str>) -> Mail {
        Mail {
            state: state.into(),
            error: error.map(str::to_owned),
            ..Mail::default()
        }
    }

    #[test]
    fn a_message_that_ended_with_a_reason_has_no_answer() {
        assert!(failed(&mail("answered", Some("the bot was deleted"))));
        assert!(!failed(&mail("answered", None)));
        assert!(!failed(&mail("waiting", Some("x"))));
        assert_eq!(state_word(&mail("answered", Some("x"))), "Failed");
        assert_eq!(state_word(&mail("waiting", None)), "Queued");
        assert_eq!(state_word(&mail("working", None)), "Working");
        assert_eq!(state_word(&mail("answered", None)), "Done");
    }

    #[test]
    fn the_check_says_how_it_stands_and_shows_the_first_line_cut_at_sixty() {
        assert_eq!(check_state(None), "Not run yet");
        assert_eq!(check_state(Some("asking")), "Waiting for you");
        assert_eq!(check_state(Some("retry")), "Failed, the bot tries again");
        assert_eq!(check_line("make test\nmake lint"), "make test");
        let long = "a".repeat(80);
        let shown = check_line(&long);
        assert_eq!(shown.chars().count(), 60);
        assert!(shown.ends_with('…'));
    }
}
