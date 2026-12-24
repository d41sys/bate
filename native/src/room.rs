//! A project's Room (`Room.tsx`, `room.ts`): one conversation with the project's bots. The message
//! box works as a bot's own; an `@` picks one bot, a message with none goes to the project's lead.
//!
//! weft does not say where the caret is, so the `@` being typed is looked for at the end of the
//! words, which is where it is when one types a name.

use crate::app::{App, Replies};
use crate::controls::{self, Tip, words};
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::projects::small_line;
use crate::resource::Resource;
use crate::routines::disclosure;
use crate::state::{Bot, Project};
use crate::times::Calendar;
use crate::tokens::*;
use crate::view::{MARKDOWN, avatar, column, column_in};
use serde_json::json;
use std::cell::RefCell;
use weft::{
    Act, Align, Cross, Cx, El, KeyEvent, Placement, Role, Side, col, el, overlay, rich, row, span,
    text, text_area, wrap_row,
};

type V = El<App>;

/// What the screen asks for, and the keys of what it keeps.
pub const LIST: &str = "room:list";
const TEXT: &str = "room:text";
const SEND: &str = "room:send";
const ABORT: &str = "room:abort";
/// The message box, and the box it is in (the list of bots is put against it).
pub const COMPOSER: &str = "room-text";
pub const BOX: &str = "room-box";

/// What the room keeps beyond the words typed.
#[derive(Default)]
pub struct Page {
    /// The bot picked from the `@` list: the message goes to it by its id.
    to: Option<String>,
    /// Escape put the list away until the next key.
    closed: bool,
    /// The bot of the list the keys are on.
    active: usize,
    /// Why a message or a Stop did not go.
    error: String,
    sending: bool,
    /// The lines of the bots, parsed once.
    md: RefCell<Replies>,
}

// ---- What `room.ts` works out ----

/// The bot a message with no `@` goes to: the project's lead, else its first bot (as the service
/// decides).
pub fn lead_of<'a>(project: &Project, members: &[&'a Bot]) -> Option<&'a Bot> {
    let id = match &project.lead {
        Some(l) if project.bots.contains(l) => l,
        _ => project.bots.first()?,
    };
    members.iter().find(|b| &b.id == id).copied()
}

/// The `@` being typed before `caret` (a byte offset), at the start or after a space: where it
/// begins, and the members whose names start with what follows it.
pub fn mention_at<'a>(
    text: &str,
    caret: usize,
    members: &[&'a Bot],
) -> Option<(usize, Vec<&'a Bot>)> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let before = &text[..caret];
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    if typed.contains('\n') || !before[..at].chars().last().is_none_or(char::is_whitespace) {
        return None;
    }
    let typed = typed.to_lowercase();
    let matches: Vec<&Bot> = members
        .iter()
        .filter(|b| b.name.to_lowercase().starts_with(&typed))
        .copied()
        .collect();
    (!matches.is_empty()).then_some((at, matches))
}

/// The text with the `@` and what was typed after it taken out (a bot picked becomes a chip, not
/// words).
pub fn without_mention(text: &str, start: usize, caret: usize) -> String {
    if start > caret
        || caret > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(caret)
    {
        return text.to_owned();
    }
    let rest = &text[caret..];
    format!(
        "{}{}",
        &text[..start],
        rest.strip_prefix(' ').unwrap_or(rest)
    )
}

// ---- What the screen asks for ----

/// What the screen asks for when it is shown: the lines of the room, and again at each one that
/// comes.
pub fn enter(app: &mut App) -> Vec<String> {
    app.projects.room = Page::default();
    if let Some(id) = app.project.clone() {
        app.watch(Resource::new(
            LIST,
            "list_room",
            json!({(field(&id)): id}),
            &["room_changed"],
        ));
    }
    Vec::new()
}

/// What a room's requests name it by.
fn field(id: &str) -> &'static str {
    if crate::rooms::is_room(id) {
        "roomId"
    } else {
        "projectId"
    }
}

struct Line {
    seq: i64,
    from: String,
    to: String,
    text: String,
    at_ms: i64,
}

fn lines(app: &App) -> Vec<Line> {
    app.state
        .pages
        .get(LIST)
        .and_then(|v| v["room"].as_array())
        .into_iter()
        .flatten()
        .map(|l| Line {
            seq: l["seq"].as_i64().unwrap_or_default(),
            from: l["from"].as_str().unwrap_or_default().to_owned(),
            to: l["to"].as_str().unwrap_or_default().to_owned(),
            text: l["text"].as_str().unwrap_or_default().to_owned(),
            at_ms: l["atMs"].as_i64().unwrap_or_default(),
        })
        .collect()
}

fn members<'a>(app: &'a App, project: &Project) -> Vec<&'a Bot> {
    app.state
        .bots
        .iter()
        .filter(|b| project.bots.contains(&b.id))
        .collect()
}

/// The `@` list the words call for, when it is not put away.
fn mention<'a>(app: &App, members: &[&'a Bot]) -> Option<(usize, Vec<&'a Bot>)> {
    if app.projects.room.closed {
        return None;
    }
    let text = app.forms.value(TEXT, "");
    mention_at(text, text.len(), members)
}

// ---- What the person does ----

/// Enter or Send: the message goes to the bot picked, else to the one its `@name` names, else to
/// the lead.
fn send(app: &mut App) {
    let Some(project) = app.project().cloned() else {
        return;
    };
    let text = app.forms.value(TEXT, "").to_owned();
    let members = members(app, &project);
    if text.trim().is_empty() || lead_of(&project, &members).is_none() || app.projects.room.sending
    {
        return;
    }
    let mut fields = json!({(field(&project.id)): project.id, "text": text});
    if let Some(to) = &app.projects.room.to {
        fields["to"] = json!(to);
    }
    app.projects.room.sending = true;
    app.run(SEND, "send_room", fields, &[]);
}

/// A message that was sent empties the box; one that was refused says why.
pub fn advance(app: &mut App) {
    if !app.projects.room.sending {
        return;
    }
    match crate::projects::outcome(app, SEND) {
        crate::projects::Outcome::Busy => {}
        crate::projects::Outcome::Failed(why) => {
            app.projects.room.sending = false;
            app.projects.room.error = why;
        }
        crate::projects::Outcome::Done(_) => {
            app.projects.room.sending = false;
            app.projects.room.error.clear();
            app.projects.room.to = None;
            app.forms.forget(TEXT);
        }
    }
}

fn stop(app: &mut App, bot: &str) {
    app.projects.room.error.clear();
    app.run(ABORT, "abort", json!({"bot": bot}), &[]);
}

/// A bot is picked from the list: its chip is set, and the `@` and the letters after it go.
fn pick(app: &mut App, act: &mut Act, bot: &str, start: usize) {
    let text = app.forms.value(TEXT, "").to_owned();
    let words = without_mention(&text, start, text.len());
    app.forms.set(TEXT, &words);
    app.projects.room.to = Some(bot.to_owned());
    app.projects.room.active = 0;
    act.focus(COMPOSER);
    act.set_caret(COMPOSER, start);
}

/// A key pressed in the box before it reads it: the list of bots takes the arrows, Enter, Tab and
/// Escape while it is open; Backspace on an empty box takes the chip away.
fn key(app: &mut App, act: &mut Act, ev: &KeyEvent) -> bool {
    let Some(project) = app.project().cloned() else {
        return false;
    };
    let members = members(app, &project);
    if let Some((start, matches)) = mention(app, &members) {
        let n = matches.len();
        let at = app.projects.room.active.min(n - 1);
        match ev.key.as_str() {
            "ArrowDown" => app.projects.room.active = (at + 1) % n,
            "ArrowUp" => app.projects.room.active = (at + n - 1) % n,
            "Enter" => {
                let id = matches[at].id.clone();
                pick(app, act, &id, start);
            }
            "Tab" if !ev.mods.ctrl => {
                let id = matches[at].id.clone();
                pick(app, act, &id, start);
            }
            "Escape" => app.projects.room.closed = true,
            _ => return false,
        }
        return true;
    }
    if ev.key == "Backspace" && app.forms.value(TEXT, "").is_empty() {
        app.projects.room.to = None;
    }
    false
}

// ---- The screen ----

/// Who said it: the face and name of a bot, or "You", whom it was said to, and when.
fn from_line(app: &App, k: &Tokens, l: &Line) -> V {
    let name = |id: &str| {
        app.state
            .bots
            .iter()
            .find(|b| b.id == id)
            .map_or("(deleted bot)".to_owned(), |b| b.name.clone())
    };
    let mut r = row().gap(SPACE_2).align(Align::Center).h(AVATAR_CHAT);
    if let Some(bot) = (!l.from.is_empty())
        .then(|| app.state.bots.iter().find(|b| b.id == l.from))
        .flatten()
    {
        r = r.child(avatar(bot, AVATAR_CHAT, k));
    }
    r = r.child(
        text(if l.from.is_empty() {
            "You".to_owned()
        } else {
            name(&l.from)
        })
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .weight(WEIGHT_STRONG)
        .color(k.fg),
    );
    if !l.to.is_empty() {
        r = r.child(words(
            format!("to {}", name(&l.to)),
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ));
    }
    r.child(words(app.zone.clock(l.at_ms), SIZE_UI, LEADING, k.fg_muted))
}

/// One line of the room: a bot's is Markdown, the person's a bubble at the end edge.
fn line(app: &App, cx: &Cx, k: &Tokens, l: &Line) -> V {
    let mut inner = col().gap(SPACE_1).pad_xy(0.0, SPACE_2);
    if l.from.is_empty() {
        inner = inner
            .pad_xy(0.0, SPACE_2)
            .align(Align::End)
            .child(from_line(app, k, l))
            .child(
                col()
                    .pad_xy(SPACE_4, SPACE_2)
                    .radius(RADIUS_BUBBLE)
                    .fill(k.bubble_user)
                    .child(
                        text(l.text.clone())
                            .font_size(SIZE_BUBBLE)
                            .line_height(LEADING_BUBBLE)
                            .color(k.fg),
                    ),
            );
        return col()
            .key(format!("room-line-{}", l.seq))
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0))
            .child(column(inner));
    }
    let mut all = app.projects.room.md.borrow_mut();
    let md = all.get(l.seq, || {
        weft_md::Markdown::new()
            .key(format!("room-m{}", l.seq))
            .style(MARKDOWN)
            .on_link(|_: &mut App, act, url| crate::app::open_link(act, url))
    });
    if md.source() != l.text {
        md.set(&l.text);
    }
    let body = md.view(cx);
    drop(all);
    column(inner.child(from_line(app, k, l)).child(body)).key(format!("room-line-{}", l.seq))
}

/// A bot of the project that works, and a small Stop, on the messages' own edge.
fn working(k: &Tokens, bot: &Bot) -> V {
    let id = bot.id.clone();
    row()
        .key(format!("room-working-{}", bot.id))
        .role(Role::Status)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(avatar(bot, AVATAR_CHAT, k))
        .child(words(
            format!("{} is working…", bot.name),
            SIZE_UI,
            LEADING,
            k.fg,
        ))
        .child(
            controls::small(
                k,
                format!("room-stop-{}", bot.id),
                &format!("Stop {}", bot.name),
                "Stop",
                false,
            )
            .on_press(move |app: &mut App| stop(app, &id)),
        )
}

/// `.chip.mention`: the bot the message goes to, and a button that takes it away.
fn chip(k: &Tokens, bot: &Bot) -> V {
    row()
        .key("room-chip")
        .gap(SPACE_1)
        .align(Align::Center)
        .pad_edges(weft::Edges {
            top: SPACE_0,
            right: SPACE_0,
            bottom: SPACE_0,
            left: SPACE_3,
        })
        .radius(RADIUS_M)
        .fill(k.tile_fill())
        .child(avatar(bot, AVATAR, k))
        .child(words(format!("@{}", bot.name), SIZE_UI, LEADING, k.fg))
        .child(
            controls::ghost(
                k,
                "room-chip-remove".to_owned(),
                &format!("Do not write to {} only", bot.name),
                "",
                false,
            )
            .pad_xy(SPACE_2, 0.0)
            .on_press_with(|app: &mut App, act| {
                app.projects.room.to = None;
                act.focus(COMPOSER);
            })
            .child(sign(Glyph::X, SIZE_SMALL, k.fg)),
        )
}

/// `.popover.start`: the bots whose names start with what was typed after the `@`, over the box.
fn mentions(app: &App, k: &Tokens, start: usize, matches: &[&Bot]) -> V {
    let at = app.projects.room.active.min(matches.len() - 1);
    let rows = matches.iter().enumerate().map(|(i, b)| {
        let id = b.id.clone();
        let mut label = col()
            .w(0.0)
            .grow(1.0)
            .child(words(&b.name, SIZE_UI, LEADING, k.fg));
        if b.busy {
            label = label.child(small_line(k, "Working…"));
        }
        let r = controls::button(k, format!("room-mention-{}", b.id), &b.name, false)
            .role(Role::Option)
            .w_full()
            .min_h(CONTROL_H + SPACE_2)
            .pad_xy(SPACE_3, SPACE_1)
            .gap(SPACE_2)
            .child(avatar(b, AVATAR, k))
            .child(label)
            .on_press_with(move |app: &mut App, act| pick(app, act, &id, start));
        if i == at {
            r.fill(k.bg_current).hover_fill(k.bg_current)
        } else {
            r.hover_fill(k.bg_hover)
        }
    });
    // An overlay over the box that takes no focus: the words go on being typed into the box, whose
    // own keys choose a line (the arrows, Enter, Tab and Esc). A press on a line picks it; a press
    // anywhere else, or Esc, puts the list away.
    overlay()
        .key("room-mentions")
        .role(Role::ListBox)
        .label("Bots of this project")
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .no_focus()
        .anchor(BOX)
        .placement(
            Placement::default()
                .side(Side::Top)
                .cross(Cross::Start)
                .gap(SPACE_2),
        )
        .on_dismiss(|app: &mut App| app.projects.room.closed = true)
        .child(
            col()
                .w(POPOVER_W)
                .pad(SPACE_2)
                .fill(k.bg_raised)
                .radius(RADIUS_L)
                .shadows(shadow_2(k.scheme))
                .children(rows),
        )
}

fn composer(app: &App, cx: &Cx, k: &Tokens, project: &Project, members: &[&Bot]) -> V {
    let lead = lead_of(project, members);
    let chosen = app
        .projects
        .room
        .to
        .as_ref()
        .and_then(|to| members.iter().find(|b| &b.id == to).copied());
    let typed = app.forms.value(TEXT, "");
    let ready = lead.is_some() && !typed.trim().is_empty() && !app.projects.room.sending;
    let room = crate::rooms::is_room(&project.id);
    let placeholder = if lead.is_some() {
        match (chosen, lead) {
            (Some(bot), _) => format!("Message {}", bot.name),
            // Only the lead gets a message with no name in it.
            (None, Some(lead)) if room => format!("Message {}, the lead", lead.name),
            _ => "Message the project's bots".to_owned(),
        }
    } else if room {
        "No bot is left in this room".to_owned()
    } else {
        "No bot is in this project yet".to_owned()
    };
    let area = text_area(COMPOSER)
        .label("Message")
        .value(typed)
        .placeholder(&placeholder)
        .disabled(lead.is_none())
        .on_change(|app: &mut App, _, new| {
            app.forms.set(TEXT, new);
            app.projects.room.closed = false;
            app.projects.room.active = 0;
        })
        .on_key_with(key)
        .on_submit(|app: &mut App, _| send(app))
        .submit_on_enter(true)
        .min_rows(1)
        .max_rows(8)
        .grow(1.0)
        .w(0.0)
        .pad_xy(SPACE_1, SPACE_2)
        .font_size(SIZE_HEAD)
        .line_height(LEADING_CHAT_HEAD)
        .color(k.fg)
        .focus_ring(weft::Color::TRANSPARENT);
    let send_button = crate::controls::icon_of(
        k,
        "room-send",
        "Send",
        Glyph::ArrowUp,
        crate::controls::Kind::Primary,
        false,
        !ready,
    )
    .tip("Send (Enter)")
    .on_press(|app: &mut App| send(app));
    let mut line = row().gap(SPACE_1).align(Align::End);
    if let Some(bot) = chosen {
        line = line.child(chip(k, bot));
    }
    line = line.child(area).child(send_button);
    let boxed = col()
        .key(BOX)
        .pad_xy(SPACE_3, SPACE_2)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_box(k.scheme, cx.focus_within(BOX)))
        .child(line);
    let mut place = col();
    if let Some((start, matches)) = mention(app, members) {
        place = place.child(mentions(app, k, start, &matches));
    }
    column_in(THREAD_W, place.child(boxed))
}

const BUSY: &str = "A bot that is busy gets it when it is free.";

/// `.hints`: what a message does, in the small size.
fn hints(app: &App, k: &Tokens, lead: Option<&Bot>, count: usize, room: bool) -> V {
    let bold = |s: &str| span(s.to_owned()).weight(WEIGHT_STRONG).color(k.fg);
    let say = |spans: Vec<weft::Span>| {
        rich(spans)
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.fg_muted)
    };
    let mut r = wrap_row().gap(SPACE_3).line_gap(0.0);
    match lead {
        Some(lead) => {
            r = r.child(say(vec![
                span("A message with no "),
                bold("@"),
                span(format!(" goes to {}, the lead.", lead.name)),
            ]));
            if count > 1 {
                r = r.child(say(vec![
                    span("Type "),
                    bold("@"),
                    span(" to write to one bot."),
                ]));
            }
            if !room {
                r = r.child(say(vec![span(BUSY)]));
            }
        }
        None => {
            r = r.child(say(vec![span(if room {
                "No bot is left in this room. Edit it to choose others."
            } else {
                "No bot is in this project yet. Add some on its Bots page."
            })]));
        }
    }
    let edges = weft::Edges {
        top: SPACE_1,
        ..weft::Edges::default()
    };
    if !room {
        return column_in(
            THREAD_W,
            r.key("room-hints").pad_xy(SPACE_3, 0.0).pad_edges(edges),
        );
    }
    // A room of chosen bots has more to say than fits under the composer: two lines there, the
    // rest a press away.
    let summary = "Busy bots, and what they see and may do";
    let more = disclosure(
        app,
        k,
        "room-more",
        summary,
        0.0,
        vec![say(vec![span(summary)])],
        || {
            [BUSY, crate::rooms::SEEN, crate::rooms::HANDS]
                .map(|words| say(vec![span(words)]))
                .into()
        },
        |_| {},
    );
    column_in(
        THREAD_W,
        col()
            .key("room-hints")
            .child(r)
            .child(more)
            .pad_xy(SPACE_3, 0.0)
            .pad_edges(edges),
    )
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens, project: &Project) -> V {
    let members = members(app, project);
    let lead = lead_of(project, &members);
    let said = lines(app);
    let mut log = col()
        .key("room-log")
        .role(Role::List)
        .label("What the bots and you said here");
    for l in &said {
        log = log.child(line(app, cx, k, l));
    }
    if said.is_empty() {
        log = log.child(
            col()
                .key("room-empty")
                .align(Align::Center)
                .pad_xy(SPACE_5, SPACE_5)
                .child(words(
                    "Nothing said here yet.",
                    SIZE_UI,
                    LEADING,
                    k.fg_muted,
                )),
        );
    }
    let mut c = col()
        .key("room")
        .role(Role::Group)
        .label(format!("Room of {}", project.name))
        .grow(1.0)
        .h(0.0)
        .child(
            col()
                .key("room-items")
                .grow(1.0)
                .h(0.0)
                .scroll_y()
                .stick_to_end()
                .child(log),
        );
    let failure = if !app.projects.room.error.is_empty() {
        Some(app.projects.room.error.clone())
    } else if let Some(why) = app.state.pages.saves.error(ABORT) {
        Some(why.to_owned())
    } else {
        app.state.pages.error(LIST).map(str::to_owned)
    };
    if let Some(why) = failure {
        c = c.child(column_in(
            THREAD_W,
            forms::error(k, &why).key("room-error").pad_xy(0.0, SPACE_1),
        ));
    }
    for b in members.iter().filter(|b| b.busy) {
        c = c.child(column_in(THREAD_W, working(k, b).w_full()).pad_xy(SPACE_5, SPACE_1));
    }
    c.child(el().h(SPACE_2).shrink(0.0))
        .child(composer(app, cx, k, project, &members))
        .child(hints(
            app,
            k,
            lead,
            members.len(),
            crate::rooms::is_room(&project.id),
        ))
        .child(el().h(SPACE_5).shrink(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BotProject;

    fn bot(id: &str, name: &str) -> Bot {
        Bot {
            id: id.to_owned(),
            name: name.to_owned(),
            project: Some(BotProject {
                id: "p".to_owned(),
                name: "P".to_owned(),
            }),
            ..Bot::default()
        }
    }

    fn project(lead: Option<&str>, bots: &[&str]) -> Project {
        Project {
            id: "p".to_owned(),
            lead: lead.map(str::to_owned),
            bots: bots.iter().map(|b| (*b).to_owned()).collect(),
            ..Project::default()
        }
    }

    #[test]
    fn a_message_with_no_at_goes_to_the_lead_else_to_the_first_bot() {
        let (a, b) = (bot("a", "Ann"), bot("b", "Bo"));
        let all = [&a, &b];
        assert_eq!(
            lead_of(&project(Some("b"), &["a", "b"]), &all).unwrap().id,
            "b"
        );
        assert_eq!(lead_of(&project(None, &["a", "b"]), &all).unwrap().id, "a");
        // A lead that left the project is not one.
        assert_eq!(
            lead_of(&project(Some("x"), &["a", "b"]), &all).unwrap().id,
            "a"
        );
        assert!(lead_of(&project(None, &[]), &[]).is_none());
    }

    #[test]
    fn an_at_at_the_start_or_after_a_space_calls_up_the_bots_whose_names_start_with_what_follows() {
        let (a, b, c) = (bot("a", "Ann"), bot("b", "Ann Lee"), bot("c", "Bo"));
        let all = [&a, &b, &c];
        let ids = |text: &str, caret: usize| {
            mention_at(text, caret, &all)
                .map(|(start, m)| (start, m.iter().map(|b| b.id.clone()).collect::<Vec<_>>()))
        };
        assert_eq!(
            ids("@", 1),
            Some((0, vec!["a".into(), "b".into(), "c".into()]))
        );
        assert_eq!(ids("hi @an", 6), Some((3, vec!["a".into(), "b".into()])));
        assert_eq!(ids("hi @ann l", 9), Some((3, vec!["b".into()])));
        // After a letter it is an address, not a mention; a second `@` or a new line ends it.
        assert_eq!(ids("me@an", 5), None);
        assert_eq!(
            ids("@an @", 5),
            Some((4, vec!["a".into(), "b".into(), "c".into()]))
        );
        assert_eq!(ids("@an\nx", 5), None);
        // Nobody has that name; the caret is before the `@`.
        assert_eq!(ids("@zed", 4), None);
        assert_eq!(ids("hi @an", 2), None);
    }

    #[test]
    fn a_pick_takes_the_at_and_what_was_typed_after_it_out_with_one_space() {
        assert_eq!(without_mention("hi @an there", 3, 6), "hi there");
        assert_eq!(without_mention("@an", 0, 3), "");
        assert_eq!(without_mention("hi @an", 3, 6), "hi ");
        assert_eq!(without_mention("@an  two", 0, 3), " two");
    }

    #[test]
    fn mention_helpers_guard_bounds_and_utf8_char_boundaries() {
        let a = bot("a", "Ann");
        let all = [&a];
        assert!(mention_at("@a", 99, &all).is_none());
        assert!(mention_at("é@a", 1, &all).is_none());
        assert!(mention_at("é @a", 1, &all).is_none());
        assert_eq!(
            mention_at("é @a", "é @a".len(), &all).map(|(s, m)| (s, m[0].id.as_str())),
            Some((3, "a"))
        );

        assert_eq!(without_mention("hi @an", 3, 99), "hi @an");
        assert_eq!(without_mention("hi @an", 5, 3), "hi @an");
        assert_eq!(without_mention("é@a", 1, 3), "é@a");
        assert_eq!(without_mention("é@a", 0, 1), "é@a");
        assert_eq!(without_mention("é @a", 3, "é @a".len()), "é ");
    }
}
