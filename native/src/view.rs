//! The window as elements: a function from [`App`] to a tree, styled by the tokens of
//! `docs/design-system.md` (`tokens`). The page it replaces is `window/ui`; each part below says
//! which of its components it is.

use crate::app::{App, COMPOSER, LOG, SEND, SHOWN_CHARS, STOP, WAKE};
use crate::chat::{self, Call, Item, Part, Said, Shown, Status};
use crate::icons::{Glyph, sign, sign_icon};
use crate::nav::{self, RowState, Shortcut};
use crate::state::Bot;
use crate::times;
use crate::tokens::*;
use weft::motion::Motion;
use weft::{
    Align, Color, ColorExt, Cursor, Cx, El, Justify, Role, col, el, list, rich, row, span, text,
    text_area,
};

type V = El<App>;

/// The width the scroll bar and the sheet's edges leave a conversation's column.
fn column_width(cx: &Cx) -> f32 {
    let (w, _) = cx.size();
    (w - SIDE_W - SPACE_2 - 2.0 * SPACE_5).clamp(240.0, CHAT_W)
}

pub fn view(app: &App, cx: &Cx) -> V {
    let k = Tokens::of(cx.scheme());
    row()
        .fill(k.bg_side)
        .on_key_with(|app: &mut App, act, ev| {
            if ev.key == "Escape" {
                let working = app.working();
                app.stop();
                return working;
            }
            let m = ev.mods;
            match nav::shortcut(&ev.key, m.cmd, m.ctrl, m.alt, m.shift) {
                Some(Shortcut::Bot(n)) => app.nth(n),
                Some(Shortcut::PreviousBot) => app.step(-1),
                Some(Shortcut::NextBot) => app.step(1),
                None => return false,
            }
            act.focus(COMPOSER);
            true
        })
        .child(sidebar(app, &k))
        .child(
            row()
                .grow(1.0)
                .w(0.0)
                .pad_xy(0.0, SPACE_2)
                .child(sheet(app, cx, &k))
                .child(el().w(SPACE_2).shrink(0.0)),
        )
        .child(
            el().key(WAKE)
                .absolute()
                .size(1.0, 1.0)
                .on_press_with(|app: &mut App, act| {
                    app.pump();
                    if std::mem::take(&mut app.to_end) {
                        act.scroll_to_end(LOG);
                    }
                }),
        )
}

// ---- The sidebar ----

/// `.avatar`: the bot's sign on a wash of its colour.
fn avatar(bot: &Bot, size: f32, k: &Tokens) -> V {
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
    let current = app.state.open.as_ref().is_some_and(|o| o.bot == bot.id);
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
                .child(el().size(8.0, 8.0).shrink(0.0).radius(4.0).fill(k.ink));
        }
        RowState::Waiting => r = r.child(badge("Needs you", k.warn_soft, k.warn)),
        RowState::Paused => r = r.child(badge("Paused", k.bg_soft, k.fg_muted)),
        RowState::Unread => r = r.child(badge("New reply", k.bg_soft, k.fg_muted)),
        RowState::Idle => {}
    }
    r
}

/// `.sidebar h2`: a section's quiet name.
fn heading(name: &str, k: &Tokens) -> V {
    col()
        .pad_xy(SPACE_2, 0.0)
        .shrink(0.0)
        .child(el().h(SPACE_1).shrink(0.0))
        .child(
            text(name)
                .role(Role::Heading)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg_muted),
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
        .child(heading("Projects", k))
        .child(projects)
        .child(heading("Bots", k))
        .child(loose)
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
        .shadow(shadow_ring(k.scheme))
        .clip();
    if !app.connected() {
        s = s.child(note("Connecting to the service…", k));
    }
    if let Some(error) = &app.state.error {
        s = s.child(banner(error, k));
    }
    let Some(bot) = app.bot() else {
        if app.state.open.is_some() {
            return s.child(note("Loading…", k));
        }
        return s.child(note("Choose a bot to talk to.", k));
    };
    s.child(header(bot, k))
        .child(conversation(app, cx, k))
        .child(composer(app, cx, k, bot))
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
fn header(bot: &Bot, k: &Tokens) -> V {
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
    row()
        .key("header")
        .h(HEAD_H)
        .shrink(0.0)
        .pad_xy(SPACE_5, 0.0)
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
        )
}

// ---- The conversation ----

fn conversation(app: &App, cx: &Cx, k: &Tokens) -> V {
    let shown = app.shown.len();
    let count = shown + usize::from(app.show_working());
    let open = app.state.open.as_ref();
    let key = format!(
        "rows-{}-{}",
        open.map_or("", |o| o.bot.as_str()),
        open.and_then(|o| o.conversation.as_deref()).unwrap_or("")
    );
    let _ = (cx, k);
    col()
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
        )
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

/// `.item`: row `i` of the conversation, on the column's two edges.
fn message(app: &App, cx: &Cx, i: usize) -> V {
    let k = Tokens::of(cx.scheme());
    let colw = column_width(cx);
    let item = app.shown.get(i).unwrap_or(&chat::WORKING);
    let before = i.checked_sub(1).and_then(|b| app.shown.get(b));
    let latest = i + 1 == app.shown.len();
    let live = app.working() && latest;
    let mut inner = col().w(colw).gap(SPACE_1).pad_xy(0.0, SPACE_2);
    let mut align_end = false;
    let mut hover = None;
    // The first thing the bot does after a message of the person's says who.
    let starts_turn = !matches!(item, Shown::Item(Item::User(_)))
        && !matches!(before, Some(b) if !matches!(b, Shown::Item(Item::User(_))))
        && app.bot().is_some();
    if starts_turn && let Some(bot) = app.bot() {
        let took = match before {
            Some(Shown::Item(Item::User(Said {
                took: Some(took), ..
            }))) => Some(times::took(*took)),
            _ => None,
        };
        inner = inner.child(from_line(bot, took, &k));
    }
    match item {
        Shown::Item(Item::User(said)) => {
            align_end = true;
            hover = Some(said.id);
            inner = inner.pad_xy(0.0, SPACE_2);
            for c in user_message(app, said, colw, &k) {
                inner = inner.child(c);
            }
        }
        Shown::Item(Item::Reply { id, text }) => inner = inner.child(reply(app, cx, *id, text)),
        Shown::Run { id, parts } => inner = inner.child(run(app, *id, parts, live, &k)),
        Shown::Plan { steps, .. } => inner = inner.child(plan(steps, &k)),
        Shown::Working => inner = inner.child(working(&k)),
        Shown::Item(item) => inner = inner.child(line(item, &k)),
    }
    let inner = if align_end {
        inner.align(Align::End)
    } else {
        inner
    };
    let mut frame = row().justify(Justify::Center).child(inner);
    if align_end {
        // A message of the person's starts a turn: more room above it.
        frame = col()
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0))
            .child(frame);
    }
    match hover {
        Some(id) => frame.on_hover(move |app: &mut App, over| {
            if over {
                app.hovered = Some(id);
            } else if app.hovered == Some(id) {
                app.hovered = None;
            }
        }),
        None => frame,
    }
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
    if let Some(at) = app.said_at(&Item::User(said.clone())) {
        let shown = app.hovered == Some(said.id);
        out.push(
            row().h(CONTROL_H_SMALL).align(Align::Center).child(
                text(at)
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg_muted)
                    .opacity(if shown { 1.0 } else { 0.0 }),
            ),
        );
    }
    out
}

/// A reply: Markdown in the page's own text, kept while the message is being drawn.
fn reply(app: &App, cx: &Cx, id: i64, words: &str) -> V {
    let mut all = app.markdown.borrow_mut();
    let md = all.get(id, || weft_md::Markdown::new().key(format!("m{id}")));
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

/// `.item.working`: three dots and a word under the last message while the bot works.
fn working(k: &Tokens) -> V {
    row()
        .gap(SPACE_1)
        .align(Align::Center)
        .h(LEADING)
        .child(
            row()
                .gap(SPACE_1)
                .children((0..3).map(|_| el().size(5.0, 5.0).radius(2.5).fill(k.fg_muted))),
        )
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
fn line(item: &Item, k: &Tokens) -> V {
    let quiet = |words: String| {
        text(words)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted)
    };
    match item {
        Item::Ended { reason, error, .. } => match reason.as_str() {
            "limit" => quiet(format!(
                "The turn stopped: {}.",
                error.as_deref().unwrap_or("it reached its step limit")
            )),
            "aborted" => quiet("Stopped.".to_owned()),
            _ => row()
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
                ),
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
    let colw = column_width(cx);
    let working = app.working();
    let placeholder = if bot.paused {
        "Resume the bot to send a message".to_owned()
    } else if working {
        "The bot is working. Stop it to send another message.".to_owned()
    } else {
        format!("Message {}", bot.name)
    };
    let words = text_area(COMPOSER)
        .value(&app.text)
        .placeholder(&placeholder)
        .on_change(|app: &mut App, _, new| app.text = new.to_owned())
        .on_submit(|app: &mut App, act| {
            if app.submit() {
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
        let ready = !app.text.trim().is_empty() && !bot.paused;
        let (fill, ink) = if ready {
            (k.ink, k.on_ink)
        } else {
            (k.bg_soft_2, k.fg_muted)
        };
        round(k, SEND, "Send", fill, Glyph::ArrowUp, ink, !ready).on_press_with(
            |app: &mut App, act| {
                if app.submit() {
                    act.scroll_to_end(LOG);
                }
            },
        )
    };
    col()
        .shrink(0.0)
        .child(el().h(SPACE_2).shrink(0.0))
        .child(
            row().justify(Justify::Center).pad_xy(SPACE_5, 0.0).child(
                col()
                    .key("box")
                    .w(colw)
                    .gap(SPACE_1)
                    // The ring is a border here, which takes a px: the padding gives it back.
                    .pad_xy(SPACE_3 - 1.0, SPACE_2 - 1.0)
                    .fill(k.bg_raised)
                    .radius(RADIUS_BOX)
                    .border(1.0, ring_box(k.scheme, false))
                    .shadow(shadow_box(k.scheme, false))
                    .child(words)
                    .child(
                        row()
                            .justify(Justify::End)
                            .align(Align::Center)
                            .child(button),
                    ),
            ),
        )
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
