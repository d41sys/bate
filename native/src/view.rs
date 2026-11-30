//! The window as elements: a function from [`App`] to a tree, styled by the tokens of
//! `docs/design-system.md` (`tokens`). The page it replaces is `window/ui`; each part below says
//! which of its components it is.

use crate::activity;
use crate::app::{ATTACH, App, BOX, COMPOSER, LOG, Popover, SEND, SHOWN_CHARS, STOP, Screen};
use crate::ask;
use crate::attention;
use crate::chat::{self, Call, Item, Part, Said, Shown, Status};
use crate::controls;
use crate::conversations;
use crate::icons::{Glyph, sign, sign_icon};
use crate::lists;
use crate::nav::{self, RowState};
use crate::state::Bot;
use crate::times;
use crate::tokens::*;
use weft::motion::{Motion, Repeat, Transition};
use weft::{
    Align, Color, ColorExt, Cursor, Cx, El, Justify, Role, col, el, list, rich, row, span, text,
    text_area,
};
use weft_md::{CodeHeader, MdStyle, Quote, TableRules};

type V = El<App>;

/// How a reply's Markdown is set: what `.bubble` does to a quote (a soft block, not a bar), a block
/// of code (no line round it, its tools over the corner while it is looked at) and a table (one
/// line under the head).
pub const MARKDOWN: MdStyle = MdStyle {
    quote: Quote::Soft,
    code_border: false,
    code_header: CodeHeader::Hover,
    table_rules: TableRules::HeadLine,
};

/// How a working mark breathes: `@keyframes beat`, `--beat` in all, out and back. The mark is
/// drawn at the low end when it comes in and moves to its own look, and back, for as long as
/// the bot works (and holds the middle under reduced motion).
fn breathing() -> Transition {
    Transition::new(Motion::ease(BEAT / 2.0).repeat(Repeat::Forever, true))
        .opacity(0.3)
        .scale(0.7)
}

/// What a bubble of the person's is a share of: the room the conversation's column has (the
/// column is `w_full().max_w(CHAT_W)`, so it is the room up to `CHAT_W`).
fn column_room(cx: &Cx) -> f32 {
    let (w, _) = cx.size();
    (w - SIDE_W - SPACE_2 - 2.0 * SPACE_5).clamp(0.0, CHAT_W)
}

pub fn view(app: &App, cx: &Cx) -> V {
    let k = Tokens::of(cx.scheme());
    row().fill(k.bg_side).child(sidebar(app, &k)).child(
        row()
            .grow(1.0)
            .w(0.0)
            .pad_xy(0.0, SPACE_2)
            .child(sheet(app, cx, &k))
            .child(el().w(SPACE_2).shrink(0.0)),
    )
}

// ---- The sidebar ----

/// `.avatar`: the bot's sign on a wash of its colour.
pub(crate) fn avatar(bot: &Bot, size: f32, k: &Tokens) -> V {
    let tint = parse_color(&bot.color).unwrap_or(k.fg_muted);
    let mark = {
        let own = bot.avatar.chars().count();
        if (1..=2).contains(&own) {
            bot.avatar.clone()
        } else {
            bot.name
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect())
                .unwrap_or_default()
        }
    };
    el().size(size, size)
        .shrink(0.0)
        .radius(RADIUS_M)
        .fill(tint.with_alpha(0.24))
        .center()
        .child(
            text(mark)
                .font_size(if size > AVATAR {
                    SIZE_CHAT_HEAD / 1.4
                } else {
                    SIZE_SMALL
                })
                .weight(WEIGHT_STRONG)
                .color(tint.mix(k.fg, 0.5)),
        )
}

/// `#rrggbb`, as a bot's colour is saved.
fn parse_color(hex: &str) -> Option<Color> {
    let digits = hex.strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(Color::hex)
}

/// A line of the sidebar: a bot's, or a page's.
fn side_row(k: &Tokens, key: String, name: &str, current: bool) -> V {
    row()
        .key(key)
        .role(Role::Button)
        .label(name)
        .h(CONTROL_H)
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(if current {
            k.bg_current
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if current { k.bg_current } else { k.bg_hover })
        .pressed_fill(k.bg_current)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Center)
}

/// `.badge`: a state on a row, a word on its own fill.
fn badge(word: &str, fill: Color, ink: Color) -> V {
    row()
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .radius(RADIUS_S)
        .fill(fill)
        .child(
            text(word)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(ink),
        )
}

fn name_text(name: &str, k: &Tokens) -> V {
    text(name)
        .max_lines(1)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .w(0.0)
        .grow(1.0)
}

fn bot_row(app: &App, k: &Tokens, bot: &Bot) -> V {
    let current =
        app.screen == Screen::Chat && app.state.open.as_ref().is_some_and(|o| o.bot == bot.id);
    let id = bot.id.clone();
    let mut r = side_row(k, format!("bot-{}", bot.id), &bot.name, current)
        .on_press_with(move |app: &mut App, act| {
            app.open(&id);
            act.focus(COMPOSER);
        })
        .child(avatar(bot, AVATAR, k))
        .child(name_text(&bot.name, k));
    match nav::row_state(bot, app.state.unread.contains(&bot.id)) {
        RowState::Working => {
            r = r
                .child(
                    text("Working…")
                        .font_size(SIZE_SMALL)
                        .color(k.fg_muted)
                        .shrink(0.0),
                )
                .child(
                    el().key(format!("pulse-{}", bot.id))
                        .size(8.0, 8.0)
                        .shrink(0.0)
                        .radius(4.0)
                        .fill(k.ink)
                        .enter(breathing()),
                );
        }
        RowState::Waiting => r = r.child(badge("Needs you", k.warn_soft, k.warn)),
        RowState::Paused => r = r.child(badge("Paused", k.bg_soft, k.fg_muted)),
        RowState::Unread => r = r.child(badge("New reply", k.bg_soft, k.fg_muted)),
        RowState::Idle => {}
    }
    r
}

/// `.sidebar h2`: a section's quiet name, and how many it holds when it has a count.
fn heading(name: &str, count: Option<usize>, k: &Tokens) -> V {
    let mut words = row().gap(SPACE_2).align(Align::Center).child(
        text(name)
            .role(Role::Heading)
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .weight(500)
            .color(k.fg_muted),
    );
    if let Some(count) = count {
        words = words.child(
            text(count.to_string())
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted.with_alpha(0.6)),
        );
    }
    col()
        .pad_xy(SPACE_2, 0.0)
        .shrink(0.0)
        .child(el().h(SPACE_1).shrink(0.0))
        .child(words)
}

/// The sidebar's first line: the page that says what needs the person, with how many.
fn activity_row(app: &App, k: &Tokens) -> V {
    let needs = app.needs();
    let mut r = side_row(
        k,
        "activity".to_owned(),
        "Activity",
        app.screen == Screen::Activity,
    )
    .on_press(|app: &mut App| app.activity())
    .child(sign_icon(Glyph::Inbox, k.fg_muted))
    .child(name_text("Activity", k));
    if needs > 0 {
        let verb = if needs == 1 { "needs" } else { "need" };
        r = r.child(badge(&format!("{needs} {verb} you"), k.warn_soft, k.warn));
    }
    r
}

/// `.talks`: the open bot's conversations, the pinned first and then the newest, a few of them.
fn talks(app: &App, k: &Tokens) -> Option<V> {
    let state = &app.state;
    let open = state.open.as_ref()?;
    if state.conversations.is_empty() {
        return None;
    }
    let live = state.conversations.iter().filter(|c| !c.archived).count();
    let mut list = col().gap(SPACE_0).shrink(0.0);
    for c in conversations::recent(&state.conversations, 8) {
        let current =
            app.screen == Screen::Chat && open.conversation.as_deref() == Some(c.id.as_str());
        let (bot, id) = (open.bot.clone(), c.id.clone());
        let said = if c.busy {
            "Working…".to_owned()
        } else {
            attention::ago(c.touched_at, app.now)
        };
        list = list.child(
            side_row(
                k,
                format!("talk-{}", c.id),
                conversations::label(c),
                current,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &id);
                act.focus(COMPOSER);
            })
            .child(name_text(conversations::label(c), k))
            .child(
                text(said)
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING)
                    .color(k.fg_muted)
                    .shrink(0.0),
            ),
        );
    }
    Some(
        col()
            .gap(SPACE_0)
            .shrink(0.0)
            .child(heading("Conversations", Some(live), k))
            .child(list),
    )
}

fn sidebar(app: &App, k: &Tokens) -> V {
    let state = &app.state;
    let lists = nav::sidebar(&state.bots, &state.projects);
    let mut projects = col().gap(SPACE_0).shrink(0.0);
    for (p, members) in &lists.projects {
        let project = &state.projects[*p];
        projects = projects
            .child(
                row()
                    .h(CONTROL_H)
                    .shrink(0.0)
                    .pad_xy(SPACE_2, 0.0)
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(sign_icon(Glyph::Folder, k.fg_muted))
                    .child(name_text(&project.name, k)),
            )
            .child(
                col()
                    .gap(SPACE_0)
                    .pad_xy(0.0, 0.0)
                    .children(members.iter().map(|&b| {
                        row()
                            .child(el().w(SPACE_3).shrink(0.0))
                            .child(bot_row(app, k, &state.bots[b]).grow(1.0).w(0.0))
                    })),
            );
    }
    let loose = col()
        .gap(SPACE_0)
        .shrink(0.0)
        .children(lists.loose.iter().map(|&b| bot_row(app, k, &state.bots[b])));
    let mut foot = col().gap(SPACE_2).shrink(0.0);
    if state.open.is_some() {
        foot = foot.child(
            row()
                .key("new-conversation")
                .role(Role::Button)
                .label("New conversation")
                .h(ROW_H)
                .shrink(0.0)
                .gap(SPACE_2)
                .radius(RADIUS_PILL)
                .fill(k.fill())
                .hover_fill(k.fill_hover())
                .animate(Motion::ease(FAST))
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .align(Align::Center)
                .justify(Justify::Center)
                .on_press_with(|app: &mut App, act| {
                    app.new_conversation();
                    act.focus(COMPOSER);
                })
                .child(sign_icon(Glyph::NewConversation, k.fg))
                .child(
                    text("New conversation")
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .weight(500)
                        .color(k.fg),
                ),
        );
    }
    col()
        .key("sidebar")
        .w(SIDE_W)
        .shrink(0.0)
        .scroll_y()
        .pad_xy(SPACE_2, SPACE_1)
        .gap(SPACE_3)
        .child(activity_row(app, k))
        .child(heading("Projects", None, k))
        .child(projects)
        .child(heading("Bots", None, k))
        .child(loose)
        .children(talks(app, k))
        .child(el().grow(1.0))
        .child(foot)
}

// ---- The sheet: the header, the conversation, the message box ----

fn sheet(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut s = col()
        .key("sheet")
        .grow(1.0)
        .w(0.0)
        .fill(k.bg)
        .radius(RADIUS_L)
        .shadows(shadow_0(k.scheme))
        .clip();
    if !app.connected() {
        s = s.child(note("Connecting to the service…", k));
    }
    if let Some(error) = &app.state.error {
        s = s.child(banner(error, k));
    }
    if app.screen == Screen::Activity {
        return s.child(activity_header(k)).child(activity::body(app, k));
    }
    let Some(bot) = app.bot() else {
        if app.state.open.is_some() {
            return s.child(note("Loading…", k));
        }
        return s.child(note("Choose a bot to talk to.", k));
    };
    let mut s = s.child(header(app, bot, k));
    if let Some(path) = &app.state.saved {
        s = s.child(
            col()
                .key("saved")
                .pad_xy(SPACE_5, SPACE_2)
                .shrink(0.0)
                .child(lists::saved(path, k)),
        );
    }
    s = s.child(conversation(app, k));
    // What the bot asks, and what waits, is between the conversation and the message box, in the
    // column's width. The box keeps its place in the sheet whether there is any or not, so that the
    // focus in it is not lost when a question comes.
    let mut waiting = col().key("asks").shrink(0.0);
    for q in &app.state.questions {
        waiting = waiting.child(
            col()
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column(ask::card(app, q, None, true, k))),
        );
    }
    if !app.state.queue.is_empty() {
        waiting = waiting.child(column(ask::queue(&app.state.queue, k)));
    }
    if let Some(attached) = lists::attached(app, k) {
        waiting = waiting.child(column(attached));
    }
    if app.state.compacted {
        waiting = waiting.child(column(
            text(
                "Done: the bot keeps the last four messages as they are and a summary of anything older. The chat here is unchanged.",
            )
            .key("compacted")
            .role(Role::Text)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted)
            .pad_xy(0.0, SPACE_1),
        ));
    }
    s = s.child(waiting).child(composer(app, cx, k, bot));
    // The list a chip opened is over the rest, and so last.
    for open in lists::open_list(app, cx, k, column_room(cx)) {
        s = s.child(open);
    }
    s
}

/// `main > header` of Activity: its name, at the sheet's start edge.
fn activity_header(k: &Tokens) -> V {
    row()
        .key("header")
        .h(HEAD_H)
        .shrink(0.0)
        .pad_xy(SPACE_5, 0.0)
        .align(Align::Center)
        .child(
            text("Activity")
                .role(Role::Heading)
                .font_size(SIZE_HEAD)
                .line_height(LEADING_HEAD)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        )
}

/// `.note`: what is loading, or what to do, in a quiet line.
fn note(words: &str, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        text(words)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted),
    )
}

/// `.banner.error`: the service refused a request; a click puts it away.
fn banner(error: &str, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        col()
            .key("error")
            .role(Role::Group)
            .label(error)
            .pad_xy(SPACE_4, SPACE_3)
            .radius(RADIUS_M)
            .fill(k.warn_soft)
            .cursor(Cursor::Pointer)
            .on_press(|app: &mut App| app.state.error = None)
            .child(
                text(error)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.warn),
            ),
    )
}

/// `main > header`: the project's name before the bot's face and name, at the sheet's start edge.
fn header(app: &App, bot: &Bot, k: &Tokens) -> V {
    let mut who = row().gap(SPACE_3).align(Align::Center).w(0.0).grow(1.0);
    if let Some(project) = &bot.project {
        who = who
            .child(
                text(&project.name)
                    .max_lines(1)
                    .font_size(SIZE_HEAD)
                    .line_height(LEADING_HEAD)
                    .color(k.fg_muted),
            )
            .child(
                text("/")
                    .font_size(SIZE_HEAD)
                    .line_height(LEADING_HEAD)
                    .color(k.fg_muted),
            );
    }
    let mut head = row()
        .key("header")
        .h(HEAD_H)
        .shrink(0.0)
        .pad_xy(SPACE_5, 0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            who.child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(avatar(bot, AVATAR, k))
                    .child(
                        text(&bot.name)
                            .role(Role::Heading)
                            .max_lines(1)
                            .font_size(SIZE_HEAD)
                            .line_height(LEADING_HEAD)
                            .weight(WEIGHT_STRONG)
                            .color(k.fg),
                    ),
            ),
        );
    if let Some(chip) = lists::conversation_chip(app, k) {
        head = head.child(
            chip.on_press_with(|app: &mut App, act| app.toggle(Popover::Conversations, act)),
        );
    }
    head
}

// ---- The conversation ----

fn conversation(app: &App, k: &Tokens) -> V {
    let count = app.shown.len();
    let open = app.state.open.as_ref();
    let key = format!(
        "rows-{}-{}",
        open.map_or("", |o| o.bot.as_str()),
        open.and_then(|o| o.conversation.as_deref()).unwrap_or("")
    );
    let mut log = col()
        .key(LOG)
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .stick_to_end()
        .selectable()
        .child(
            list(
                key,
                count,
                |i| i,
                |app: &App, cx: &Cx, i| message(app, cx, i),
            )
            .row_text(|app: &App, i| row_text(app, i)),
        );
    if app.show_working() {
        // After the list, not a row of it: a row that is built does not play how it comes in.
        log = log.child(working_row(app, k));
    }
    log
}

/// What a row says as plain text, for a copy that reaches a row that is not built.
fn row_text(app: &App, i: usize) -> String {
    match app.shown.get(i) {
        Some(Shown::Item(Item::User(said))) => said.text.clone(),
        Some(Shown::Item(Item::Reply { text, .. })) => text.clone(),
        Some(Shown::Item(Item::Thinking { text, .. })) => text.clone(),
        Some(Shown::Item(Item::Steered { text, .. })) => format!("You steered: {text}"),
        Some(Shown::Run { parts, .. }) => chat::describe(parts, false).text,
        Some(Shown::Plan { steps, .. }) => steps
            .iter()
            .map(|s| s.step.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `.item`: row `i` of the conversation, in the column.
fn message(app: &App, cx: &Cx, i: usize) -> V {
    let k = Tokens::of(cx.scheme());
    let item = app.shown.get(i).expect("a row of the list is a shown item");
    let before = i.checked_sub(1).and_then(|b| app.shown.get(b));
    let latest = i + 1 == app.shown.len();
    let live = app.working() && latest;
    let mut inner = col().gap(SPACE_1).pad_xy(0.0, SPACE_2);
    if !matches!(item, Shown::Item(Item::User(_)))
        && let Some(head) = turn_head(app, before, &k)
    {
        inner = inner.child(head);
    }
    let mut person = false;
    match item {
        Shown::Item(Item::User(said)) => {
            person = true;
            inner = inner.pad_xy(0.0, SPACE_2).align(Align::End);
            for c in user_message(app, said, column_room(cx), &k) {
                inner = inner.child(c);
            }
        }
        Shown::Item(Item::Reply { id, text }) => {
            inner = inner.child(reply(app, cx, *id, text)).child(
                tray(
                    &k,
                    vec![
                        copy_button(
                            format!("copy-reply-{id}"),
                            "Copy the reply",
                            text.clone(),
                            &k,
                        ),
                        read_button(app, *id, text, &k),
                    ],
                )
                .absolute()
                .bottom(0.0)
                .right(0.0),
            );
        }
        Shown::Run { id, parts } => inner = inner.child(run(app, *id, parts, live, &k)),
        Shown::Plan { steps, .. } => inner = inner.child(plan(steps, &k)),
        Shown::Item(item) => inner = inner.child(line(app, item, latest, &k)),
    }
    let frame = column(inner);
    if person {
        // A message of the person's starts a turn: more room above it.
        return col()
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0))
            .child(frame);
    }
    frame
}

/// The conversation's column: as wide as the sheet leaves room for up to `CHAT_W`, in the middle
/// of the room, with the sheet's padding at its two edges.
fn column(inner: V) -> V {
    col()
        .align(Align::Center)
        .pad_xy(SPACE_5, 0.0)
        .child(inner.w_full().max_w(CHAT_W))
}

/// `.item .from`: who said it, for the first thing the bot does after a message of the person's
/// (`before` is what is above it).
fn turn_head(app: &App, before: Option<&Shown>, k: &Tokens) -> Option<V> {
    if matches!(before, Some(b) if !matches!(b, Shown::Item(Item::User(_)))) {
        return None;
    }
    let bot = app.bot()?;
    let took = match before {
        Some(Shown::Item(Item::User(Said {
            took: Some(took), ..
        }))) => Some(times::took(*took)),
        _ => None,
    };
    Some(from_line(bot, took, k))
}

/// `.item .from`: who said it, at the head of the bot's turn.
fn from_line(bot: &Bot, took: Option<String>, k: &Tokens) -> V {
    let mut r = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .h(AVATAR_CHAT)
        .child(avatar(bot, AVATAR_CHAT, k));
    r = r.child(
        text(&bot.name)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .weight(WEIGHT_STRONG)
            .color(k.fg),
    );
    if let Some(took) = took {
        r = r.child(
            text(took)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    r
}

/// `.item.user`: a bubble at the end edge, and under it when it was said.
fn user_message(app: &App, said: &Said, colw: f32, k: &Tokens) -> Vec<V> {
    let long = chat::is_long(&said.text);
    let whole = app.whole.get(&said.id).copied().unwrap_or(false);
    let mut body = text(said.text.clone())
        .font_size(SIZE_BUBBLE)
        .line_height(LEADING_BUBBLE)
        .color(k.fg);
    if said.past {
        body = body.opacity(0.5);
    }
    let mut bubble = col()
        .pad_xy(SPACE_4, SPACE_2)
        .radius(RADIUS_BUBBLE)
        .fill(k.bubble_user)
        .clip()
        .child(body);
    // At most three quarters of the column; one that is short is as wide as its words.
    let lines = said.text.split('\n').count();
    if lines > 1 || said.text.chars().count() as f32 * 7.2 > colw * 0.75 - 2.0 * SPACE_4 {
        bubble = bubble.w(colw * 0.75);
    }
    if long && !whole {
        bubble = bubble.h(BUBBLE_FOLDED_H);
    }
    let mut out = vec![bubble];
    if long {
        let id = said.id;
        out.push(
            row()
                .key(format!("whole-{id}"))
                .role(Role::Button)
                .label(if whole { "Show less" } else { "Show all" })
                .h(CONTROL_H_SMALL)
                .pad_xy(SPACE_2, 0.0)
                .radius(RADIUS_M)
                .hover_fill(k.bg_hover)
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .align(Align::Center)
                .on_press(move |app: &mut App| {
                    let now = app.whole.get(&id).copied().unwrap_or(false);
                    app.whole.insert(id, !now);
                })
                .child(
                    text(if whole { "Show less" } else { "Show all" })
                        .font_size(SIZE_SMALL)
                        .weight(500)
                        .color(k.fg_muted),
                ),
        );
    }
    // `.item .meta`: what can be done with it, and when it was said, while it is pointed at.
    let busy = !app.free();
    let mut actions = row().child(copy_button(
        format!("copy-{}", said.id),
        "Copy the message",
        said.text.clone(),
        k,
    ));
    // Retry, Edit and Fork go back in the conversation: not past what it has been taken back to,
    // and not for an installed agent's.
    if !said.past && app.can_go_back() {
        let (id, nonce) = (said.id, said.nonce.clone());
        let words = said.text.clone();
        let (retry, edit, fork) = (
            (nonce.clone(), words.clone()),
            (nonce.clone(), words.clone()),
            (nonce, words),
        );
        actions = actions
            .child(
                controls::tool(k, format!("retry-{id}"), "Retry", Glyph::Retry, busy)
                    .on_press(move |app: &mut App| app.retry(&retry.0, &retry.1)),
            )
            .child(
                controls::tool(k, format!("edit-{id}"), "Edit", Glyph::Pencil, busy)
                    .on_press_with(move |app: &mut App, act| app.edit(&edit.0, &edit.1, act)),
            )
            .child(
                controls::tool(k, format!("fork-{id}"), "Fork", Glyph::Fork, busy)
                    .on_press(move |app: &mut App| app.fork(&fork.0, &fork.1)),
            );
    }
    let mut meta = row()
        .h(CONTROL_H_SMALL)
        .gap(SPACE_1)
        .align(Align::Center)
        .show_on_hover()
        .animate(Motion::ease(FAST))
        .child(actions);
    if let Some(at) = app.said_at(&Item::User(said.clone())) {
        meta = meta.child(
            text(at)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
        );
    }
    out.push(meta);
    out
}

/// Copy, a control wide, quiet until pointed at.
fn copy_button(key: String, label: &str, words: String, k: &Tokens) -> V {
    controls::tool(k, key, label, Glyph::Copy, false)
        .on_press_with(move |_: &mut App, act| act.copy(words.clone()))
}

/// `.item > .actions`: a reply's tray, over the end of the message where the reading stops, on a
/// raised fill and a faint lift; there while the message is pointed at or holds the focus.
fn tray(k: &Tokens, buttons: Vec<V>) -> V {
    row()
        .pad(SPACE_0)
        .radius(RADIUS_M)
        .fill(k.bg_raised)
        .shadows(shadow_1(k.scheme))
        .show_on_hover()
        .animate(Motion::ease(FAST))
        .children(buttons)
}

/// Read aloud, or, while the reply is being read, Stop reading.
fn read_button(app: &App, id: i64, words: &str, k: &Tokens) -> V {
    if app.reading == Some(id) {
        return controls::tool(k, format!("read-{id}"), "Stop reading", Glyph::Stop, false)
            .on_press(|app: &mut App| app.stop_reading());
    }
    let words = words.to_owned();
    controls::tool(
        k,
        format!("read-{id}"),
        "Read aloud",
        Glyph::Speaker,
        !app.free(),
    )
    .on_press(move |app: &mut App| app.read_aloud(id, &words))
}

/// A reply: Markdown in the page's own text, kept while the message is being drawn.
fn reply(app: &App, cx: &Cx, id: i64, words: &str) -> V {
    let mut all = app.markdown.borrow_mut();
    let md = all.get(id, || {
        weft_md::Markdown::new()
            .key(format!("m{id}"))
            .style(MARKDOWN)
    });
    let have = md.source().len();
    if md.source() != words {
        if words.len() >= have && words.is_char_boundary(have) && words.starts_with(md.source()) {
            md.push_str(&words[have..]);
        } else {
            md.set(words);
        }
    }
    md.view(cx)
}

/// `.item.working`: three dots and a word under the last message while the bot works; the
/// first thing the bot does after a message of the person's says who.
fn working_row(app: &App, k: &Tokens) -> V {
    let mut inner = col().gap(SPACE_1).pad_xy(0.0, SPACE_2);
    if let Some(head) = turn_head(app, app.shown.last(), k) {
        inner = inner.child(head);
    }
    column(inner.child(working(k)))
}

fn working(k: &Tokens) -> V {
    row()
        .gap(SPACE_1)
        .align(Align::Center)
        .h(LEADING)
        .child(row().gap(SPACE_1).children((0..3).map(|n| {
            el().key(format!("working-dot-{n}"))
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(k.fg_muted)
                .enter(breathing())
        })))
        .child(
            text("Working…")
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg_muted),
        )
}

/// `.item.plan`: a mark for each step: to do, at it now, done.
fn plan(steps: &[chat::Step], k: &Tokens) -> V {
    col()
        .gap(SPACE_1)
        .pad_xy(0.0, SPACE_1)
        .children(steps.iter().map(|s| {
            let (glyph, ink) = match s.status {
                Status::Done => (Glyph::CircleCheck, k.fg_muted),
                Status::InProgress => (Glyph::CircleDot, k.accent),
                Status::Pending => (Glyph::Circle, k.fg_muted),
            };
            let now = s.status == Status::InProgress;
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(sign(glyph, 14.0, ink))
                .child(
                    text(s.step.clone())
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .weight(if now { WEIGHT_STRONG } else { 400 })
                        .color(if now { k.fg } else { k.fg_muted })
                        .w(0.0)
                        .grow(1.0),
                )
        }))
}

fn dot(color: Color, opacity: f32) -> V {
    el().size(5.0, 5.0)
        .shrink(0.0)
        .radius(2.5)
        .fill(color)
        .opacity(opacity)
}

fn mono(words: &str, size: f32, line: f32, ink: Color) -> V {
    rich([span(words.to_owned()).mono()])
        .font_size(size)
        .line_height(line)
        .color(ink)
}

/// At most `SHOWN_CHARS` of a text, with a mark where it was cut.
fn bounded(words: &str) -> String {
    match words.char_indices().nth(SHOWN_CHARS) {
        Some((at, _)) => format!("{}…", &words[..at]),
        None => words.to_owned(),
    }
}

/// A call's detail: behind a rule, not in a well.
fn detail(words: &str, k: &Tokens) -> V {
    let text = bounded(words);
    let lines = text.split('\n').count() as f32;
    let mut body = col()
        .grow(1.0)
        .w(0.0)
        .pad_xy(SPACE_3, 0.0)
        .child(mono(&text, SIZE_SMALL, LEADING, k.fg_muted));
    if lines * LEADING > 8.0 * LEADING {
        body = body.h(8.0 * LEADING).scroll_y();
    }
    row()
        .pad_xy(0.0, SPACE_1)
        .child(el().w(1.0).shrink(0.0).fill(k.border_strong))
        .child(body)
}

/// `.item.run`: one line that says what was done, which opens to a row for each call.
fn run(app: &App, id: i64, parts: &[Part], live: bool, k: &Tokens) -> V {
    let described = chat::describe(parts, live);
    let open = app.runs.get(&id).copied().unwrap_or(live);
    let mut summary = row()
        .key(format!("run-{id}"))
        .role(Role::Button)
        .label(described.text.clone())
        .gap(SPACE_2)
        .pad_xy(0.0, SPACE_1)
        .align(Align::Center)
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .on_press(move |app: &mut App| {
            app.runs.insert(id, !open);
        })
        .child(if described.running {
            dot(k.accent, 1.0)
        } else if described.failed > 0 {
            dot(k.danger, 1.0)
        } else {
            dot(k.fg_muted, 0.45)
        })
        .child({
            let mut spans = vec![span(described.text).color(k.fg_muted)];
            if described.failed > 0 {
                spans.push(span(format!(", {} failed", described.failed)).color(k.danger));
            }
            rich(spans).font_size(SIZE_UI).line_height(LEADING)
        });
    summary = summary.child(sign(
        if open {
            Glyph::ChevronDown
        } else {
            Glyph::ChevronRight
        },
        12.0,
        k.fg_muted,
    ));
    let mut out = col().child(row().child(summary));
    if open {
        out = out.child(
            col()
                .pad_xy(0.0, SPACE_0)
                .children(parts.iter().map(|part| part_row(app, part, live, k))),
        );
    }
    out
}

fn part_row(app: &App, part: &Part, live: bool, k: &Tokens) -> V {
    match part {
        Part::Thinking { text: words, .. } => row()
            .gap(SPACE_2)
            .pad_xy(0.0, SPACE_0)
            .child(
                el().h(LEADING)
                    .shrink(0.0)
                    .center()
                    .child(dot(k.fg_muted, 0.45)),
            )
            .child(
                text(bounded(words))
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg_muted)
                    .w(0.0)
                    .grow(1.0),
            ),
        Part::Tool(call) => call_row(app, call, live, k),
    }
}

fn call_row(app: &App, call: &Call, live: bool, k: &Tokens) -> V {
    let id = call.id;
    let open = app.calls.get(&id).copied().unwrap_or(false);
    let bad = call.is_error == Some(true);
    let mark = if bad {
        dot(k.danger, 1.0)
    } else if live && call.output.is_none() {
        dot(k.accent, 1.0)
    } else {
        dot(k.fg_muted, 0.45)
    };
    let aim = chat::aim(call);
    let mut head = row()
        .key(format!("call-{id}"))
        .role(Role::Button)
        .label(aim.to_string())
        .gap(SPACE_2)
        .pad_xy(0.0, SPACE_0)
        .align(Align::Start)
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .on_press(move |app: &mut App| {
            app.calls.insert(id, !open);
        })
        .child(el().h(LEADING).shrink(0.0).center().child(mark))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .child(mono(&bounded(&aim), SIZE_SMALL, LEADING, k.fg_muted).max_lines(1)),
        );
    if bad {
        head = head.child(
            text(" failed")
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.danger),
        );
    }
    let mut out = col().child(head);
    if open {
        let given = chat::given(&call.args);
        out = out.child(
            col()
                .pad_xy(SPACE_3, 0.0)
                .child(detail(&given, k))
                .children(call.output.as_deref().map(|o| detail(o, k))),
        );
    }
    out
}

/// What is not a reply, a run, a plan or the person's: one quiet line, or a card.
fn line(app: &App, item: &Item, latest: bool, k: &Tokens) -> V {
    let quiet = |words: String| {
        text(words)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted)
    };
    // Retry and Continue are on the newest line only: an older turn's end is past mending.
    let busy = !app.free();
    let retry = || {
        (latest && app.last_prompt().is_some()).then(|| {
            controls::small(k, "retry-turn".to_owned(), "Retry", "Retry", busy)
                .on_press(|app: &mut App| app.again())
        })
    };
    match item {
        Item::Ended { reason, error, .. } => match reason.as_str() {
            "limit" => {
                let mut r = row().gap(SPACE_2).align(Align::Center).child(quiet(format!(
                    "The turn stopped: {}.",
                    error.as_deref().unwrap_or("it reached its step limit")
                )));
                if latest {
                    r = r.child(
                        controls::small(k, "continue-turn".to_owned(), "Continue", "Continue", busy)
                            .on_press(|app: &mut App| app.proceed()),
                    );
                }
                r
            }
            "aborted" => {
                let mut r = row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(quiet("Stopped.".to_owned()));
                if let Some(b) = retry() {
                    r = r.child(b);
                }
                r
            }
            _ => {
                let mut r = row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .pad_xy(SPACE_3, SPACE_2)
                    .radius(RADIUS_L)
                    .fill(k.danger.with_alpha(0.05))
                    .border(1.0, k.danger.with_alpha(0.30))
                    .child(sign(Glyph::CircleAlert, 14.0, k.danger))
                    .child(
                        text(format!(
                            "The reply failed: {}",
                            error.as_deref().unwrap_or(reason)
                        ))
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .color(k.fg)
                        .w(0.0)
                        .grow(1.0),
                    );
                if let Some(b) = retry() {
                    r = r.child(b);
                }
                r
            }
        },
        Item::Checked {
            result, note, by, ..
        } => quiet(chat::check_text(
            *result,
            note,
            by.as_deref().unwrap_or(""),
        )),
        Item::Steered { text, .. } => quiet(format!("You steered: {text}")),
        Item::Forked { .. } => quiet(
            "Forked here. The bot goes on from before the greyed messages above; they are kept to read."
                .to_owned(),
        ),
        Item::Retrying {
            attempt,
            of,
            wait_ms,
            error,
            ..
        } => quiet(format!(
            "The model did not answer ({error}). Trying again in {} s (retry {attempt} of {of}).",
            (wait_ms / 1000).max(1)
        )),
        // Replies, calls, thinking and the person's own are drawn by their own parts.
        Item::User(_) | Item::Reply { .. } | Item::Thinking { .. } | Item::Tool(_) => quiet(String::new()),
    }
}

// ---- The message box ----

/// `.composer`: a box that stands out from the sheet at the log's foot, with the words in the
/// first row and the one round button under them, at the end.
fn composer(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let working = app.working();
    let agent = bot.agent.as_ref().is_some_and(|a| !a.is_empty());
    let placeholder = if bot.paused {
        "Resume the bot to send a message".to_owned()
    } else if working && agent {
        "Enter queues it for when the bot is done".to_owned()
    } else if working {
        "Enter queues it for when the bot is done, ⌥Enter steers the turn now".to_owned()
    } else if !app.state.questions.is_empty() {
        "Or say what to do instead: that denies the request".to_owned()
    } else {
        format!("Message {}", bot.name)
    };
    let words = text_area(COMPOSER)
        .value(&app.text)
        .placeholder(&placeholder)
        .on_change(|app: &mut App, _, new| app.text = new.to_owned())
        .on_key_with(|app: &mut App, act, ev| app.composer_key(act, ev))
        .on_paste(|app: &mut App, _, item| {
            if !item.files.is_empty() {
                app.attach(item.files);
            }
        })
        .on_submit(|app: &mut App, act| {
            if app.submit(false) {
                act.scroll_to_end(LOG);
            }
        })
        .submit_on_enter(true)
        .min_rows(1)
        .max_rows(8)
        .pad_xy(SPACE_1, SPACE_2)
        .font_size(SIZE_HEAD)
        .line_height(LEADING_CHAT_HEAD)
        .color(k.fg)
        .focus_ring(Color::TRANSPARENT);
    let button = if working {
        round(k, STOP, "Stop the bot", k.ink, Glyph::Stop, k.on_ink, false)
            .on_press(|app: &mut App| app.stop())
    } else {
        let ready = !app.message().is_empty()
            && !bot.paused
            && !app.state.uploading()
            && !app.state.changing();
        let (fill, ink) = if ready {
            (k.ink, k.on_ink)
        } else {
            (k.bg_soft_2, k.fg_muted)
        };
        round(k, SEND, "Send", fill, Glyph::ArrowUp, ink, !ready).on_press_with(
            |app: &mut App, act| {
                if app.submit(false) {
                    act.scroll_to_end(LOG);
                }
            },
        )
    };
    let attach = round(
        k,
        ATTACH,
        "Attach files",
        Color::TRANSPARENT,
        Glyph::Plus,
        k.fg_muted,
        false,
    )
    .on_press(|app: &mut App| app.choose_files());
    let model = lists::model_chip(app, k)
        .on_press_with(|app: &mut App, act| app.toggle(Popover::Model, act));
    col()
        .shrink(0.0)
        .child(el().h(SPACE_2).shrink(0.0))
        .child(column(
            col()
                .key(BOX)
                .gap(SPACE_1)
                .pad_xy(SPACE_3, SPACE_2)
                .fill(k.bg_raised)
                .radius(RADIUS_BOX)
                // While the words are being written the ring is stronger.
                .shadows(shadow_box(k.scheme, cx.focus_within(BOX)))
                .child(words)
                .child(
                    row()
                        .gap(SPACE_1)
                        .align(Align::Center)
                        .child(attach)
                        .child(el().grow(1.0))
                        .child(model)
                        .child(button),
                ),
        ))
        .child(el().h(SPACE_5).shrink(0.0))
}

/// `button.round`: one sign in a circle.
fn round(
    k: &Tokens,
    key: &str,
    label: &str,
    fill: Color,
    glyph: Glyph,
    ink: Color,
    disabled: bool,
) -> V {
    let hover = if fill == k.ink {
        k.ink.mix(k.bg, 0.16)
    } else if fill == Color::TRANSPARENT {
        k.bg_hover
    } else {
        k.bg_soft_3
    };
    row()
        .key(key)
        .role(Role::Button)
        .label(label)
        .size(CONTROL_H, CONTROL_H)
        .shrink(0.0)
        .radius(RADIUS_PILL)
        .fill(fill)
        .hover_fill(hover)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .disabled(disabled)
        .center()
        .child(sign_icon(glyph, ink))
}
