//! The window as elements: a function from [`App`] to a tree, styled by the tokens of
//! `docs/design-system.md` (`tokens`). The page it replaces is `window/ui`; each part below says
//! which of its components it is.

use crate::addons;
use crate::app::{
    ATTACH, App, BOX, COMPOSER, LOG, Popover, SEND, SHOWN_CHARS, STOP, Screen, open_link,
};
use crate::ask;
use crate::avatars::{self, Alive};
use crate::bot_lists;
use crate::brief;
use crate::call_words;
use crate::changes;
use crate::chat::{self, Call, Interrupted, Item, Part, Said, Shown, Status};
use crate::controls::Kind;
use crate::controls::{self, Tip};
use crate::conversations;
use crate::glass;
use crate::icons::{Glyph, sign, sign_icon};
use crate::later;
use crate::lists;
use crate::live_strip;
use crate::nav::{self, RowState};
use crate::pages;
use crate::settings;
use crate::shell::Start;
use crate::starters;
use crate::state::Bot;
use crate::talk;
use crate::text_size;
use crate::times;
use crate::today;
use crate::tokens::*;
use crate::voice::{self, VoiceState};
use weft::motion::Motion;
use weft::{
    Align, Color, ColorExt, Cross, Cursor, Cx, Edges, El, Justify, Placement, Rect, Reorder, Role,
    Side, col, el, list, overlay, row, text, text_area, wrap_row,
};
use weft_kit::{MascotState, Tone as KitTone};
use weft_md::{CodeHeader, MdStyle, Quote, TableRules};

type V = El<App>;

/// How a reply's Markdown is set, as weft draws it: a quote with a bar at its start, code in a
/// block of its own tone under a strip with its language and its Copy, a table with one line, under
/// its head.
pub const MARKDOWN: MdStyle = MdStyle {
    quote: Quote::Bar,
    code_border: false,
    code_header: CodeHeader::Always,
    table_rules: TableRules::HeadLine,
};

/// The window is too narrow for the sidebar beside the page.
pub(crate) fn narrow(cx: &Cx) -> bool {
    cx.size().0 < DRAWER_W
}

/// The width the sidebar takes beside the page.
pub(crate) fn side_taken(cx: &Cx) -> f32 {
    if narrow(cx) { 0.0 } else { SIDE_W }
}

/// The room a page has beside the sidebar and what stands at its right.
pub(crate) fn page_room(app: &App, cx: &Cx) -> f32 {
    cx.size().0
        - side_taken(cx)
        - changes::taken(app, cx)
        - crate::pane::taken(app, cx)
        - crate::panel::taken(app, cx)
}

/// The room the conversation's column has (the
/// column is `w_full().max_w(THREAD_W)`, so it is the room up to `THREAD_W`).
pub(crate) fn column_room(app: &App, cx: &Cx) -> f32 {
    (page_room(app, cx) - 2.0 * SPACE_5).clamp(0.0, THREAD_W)
}

pub fn view(app: &App, cx: &Cx) -> V {
    let k = Tokens::of(cx.scheme());
    // The sidebar, the page and what stands beside it go from the window's top to its bottom: their
    // tones part them, with no gap and no line. A day turns over without the service saying
    // anything: every window looks each minute.
    let mut window = glass::window(row().on_interval(60.0, App::tick), &k);
    let tint = glass::chosen().tint(&k);
    if !narrow(cx) {
        let side = glass::side(sidebar(app, cx, &tint));
        window = window.child(side.w(SIDE_W).shrink(0.0));
    }
    window = window
        .child(sheet(app, cx, &tint))
        .children(changes::pane(app, cx, &tint))
        .children(crate::pane::pane(app, cx, &tint))
        .children(crate::panel::panel(app, cx, &tint));
    if narrow(cx) && app.drawer {
        window = window.children(drawer(app, cx, &k));
    }
    // What is too wide for the row floats over all of it, with the scrim that closes it.
    window = window
        .children(changes::overlay(app, cx, &k))
        .children(crate::pane::overlay(app, cx, &k))
        .children(crate::panel::overlay(app, cx, &k));
    // The list or menu a chip or a title opened: weft draws it over the rest.
    // The palette is a sheet over all of it.
    window
        .children(crate::rooms::dialog(app, cx, &k))
        .children(crate::conversation_delete::dialog(app, cx, &k))
        .children(crate::meeting::dialog(app, cx, &k))
        .children(lists::open_list(app, cx, &k))
        .children(crate::call_pictures::large(app, cx, &k))
        .children(crate::table_view::menu(app, cx))
        .children(crate::table_view::large(app, cx, &k))
        .children(crate::palette::view(app, cx, &k))
}

/// The sidebar over the page of a narrow window, whole: its first bar has the window's own buttons
/// on it, as it has in a wide one. A press outside it and Escape shut it.
fn drawer(app: &App, cx: &Cx, k: &Tokens) -> [V; 2] {
    let (window_w, window_h) = cx.size();
    let scrim = el()
        .key("nav-scrim")
        .role(Role::Button)
        .label("Close the sidebar")
        .absolute()
        .left(0.0)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .fill(k.scrim)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .on_press(|app: &mut App| app.drawer = false);
    let sheet = weft::overlay()
        .key("nav-drawer")
        .role(Role::Dialog)
        .modal()
        .label("Sidebar")
        .enter(weft::Transition::fade(Motion::ease(SLOW)).offset(-SPACE_5, 0.0))
        .exit(crate::controls::arrive())
        .anchor_rect(Rect::new(0.0, 0.0, 0.0, window_h))
        .placement(Placement::default().side(Side::Right).gap(0.0).margin(0.0))
        .initial_focus(if app.screen == Screen::Settings {
            settings::BACK
        } else {
            "search"
        })
        .on_dismiss(|app: &mut App| app.drawer = false)
        .on_key(|app: &mut App, ev| ev.key == "Escape" && std::mem::take(&mut app.drawer))
        .h(window_h)
        .child(
            sidebar(app, cx, k)
                .w((window_w - 2.0 * SPACE_6).min(SIDE_W))
                .h(window_h),
        );
    [scrim, sheet]
}

// ---- The sidebar ----

/// `.avatar`: the bot's sign on a wash of its colour.
pub(crate) fn avatar(bot: &Bot, size: f32, k: &Tokens) -> V {
    let font = if size > AVATAR { SIZE_UI } else { SIZE_SMALL };
    avatar_sized(bot, size, font, k)
}

/// `.avatar` whose letter is `font` px: the greeting's face is 36 px with a 19 px letter.
pub(crate) fn avatar_sized(bot: &Bot, size: f32, font: f32, k: &Tokens) -> V {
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
    let ink = tint.mix(k.fg, 0.5);
    if let Some(tile) = mascot_tile(bot, size, k, Alive::default()) {
        return tile;
    }
    let face = face_tile(tint, size);
    // The icon of that name (`.avatar svg.lucide`: four fifths of the face), else the characters.
    if let Some(sign) = avatars::sign(&bot.avatar, 0.8 * size, true, ink) {
        return face.child(sign);
    }
    face.child(text(mark).font_size(font).weight(WEIGHT_STRONG).color(ink))
}

/// The wash of the bot's colour that its sign stands on.
fn face_tile(tint: Color, size: f32) -> V {
    el().size(size, size)
        .shrink(0.0)
        .radius(RADIUS_M)
        .fill(tint.with_alpha(0.24))
        .center()
}

/// The face of a bot that has a mascot, doing what `alive` says; none for any other bot. A large
/// one stands on the page by itself: its dots are pale on a wash of their own colour.
pub(crate) fn mascot_tile(bot: &Bot, size: f32, k: &Tokens, alive: Alive) -> Option<V> {
    let tint = parse_color(&bot.color).unwrap_or(k.fg_muted);
    let key = format!("mascot-{}-{size}", bot.id);
    let drawn = avatars::mascot(&bot.avatar, key, size, tint, k, alive)?;
    let place = if size < avatars::MASCOT_SIDE {
        face_tile(tint, size)
    } else {
        el().size(size, size).shrink(0.0).center()
    };
    Some(
        place
            .key(format!("mascot-{}-{}", bot.id, bot.avatar))
            .child(drawn),
    )
}

/// `#rrggbb`, as a bot's colour is saved.
pub(crate) fn parse_color(hex: &str) -> Option<Color> {
    let digits = hex.strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(Color::hex)
}

/// A line of the sidebar: a bot's, or a page's.
fn side_row(k: &Tokens, key: String, name: &str, current: bool) -> V {
    lit(k, current, side_line(k, key, name))
}

/// `line` with the fill of a list's row: the list is a `hover_group`, so while the pointer is on
/// another row the fill is there, and the `current` one is told by its words' weight. The fill
/// slides from row to row with the hand, which only a row that is `animate` lets it do.
fn lit(k: &Tokens, current: bool, line: V) -> V {
    let line = line.animate(Motion::ease(FAST));
    if current {
        line.fill(k.bg_current)
            .hover_fill(k.bg_current)
            .yield_fill(k.bg_current.with_alpha(0.0))
    } else {
        line.hover_fill(k.bg_hover)
    }
}

/// `side_row` with no fill of its own.
fn side_line(k: &Tokens, key: String, name: &str) -> V {
    row()
        .key(key)
        .role(Role::Button)
        .label(name)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .h(FIELD_H)
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .pressed_fill(k.bg_current)
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Center)
}

/// The name of a browser profile as it stands beside a bot's: a name may be 32 characters long, and
/// the bot's own comes first.
fn short(profile: &str) -> String {
    const FEW: usize = 10;
    if profile.chars().count() <= FEW {
        return profile.to_owned();
    }
    let start: String = profile.chars().take(FEW - 1).collect();
    format!("{}…", start.trim_end())
}

/// The bot's non-default browser profile in the header, as a button that offers the others.
fn profile_pill_button(key: String, label: &str, k: &Tokens) -> V {
    controls::small(k, key, &format!("Browser profile: {label}"), label, false)
}

/// The name in a row of the sidebar; one that is cut is shown whole to who points at it.
fn name_text(name: &str, current: bool, k: &Tokens) -> V {
    text(name)
        .weight(if current { 500 } else { 400 })
        .max_lines(1)
        .tooltip_when_cut()
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .w(0.0)
        .grow(1.0)
}

/// `li.bot`: a bot's row, and over its end the `⋯` that opens the menu of the bot. The row opens
/// the bot and leaves in front the page a bot's page was (Routines, Memory, Files, Channels, Settings);
/// it is the `index`th of `order`'s list, so it is dragged up or down among the bots shown with it
/// (a line shows where it lands), and moved by Alt+↑ and Alt+↓ too.
fn bot_row(app: &App, cx: &Cx, k: &Tokens, bot: &Bot, order: &Reorder<App>, index: usize) -> V {
    let current = app.screen.of_bot() && app.state.open.as_ref().is_some_and(|o| o.bot == bot.id);
    let id = bot.id.clone();
    let row_key = format!("bot-{}", bot.id);
    // The drawer keeps to what a window has no other way to: the header of the chat already offers
    // the conversations, and listed here they pushed the other bots out of sight.
    let unfolded = !narrow(cx) && app.state.unfolded.contains(&bot.id);
    // With its conversations listed under it, the one that is open has the fill: one row of the
    // sidebar has it at a time.
    let listed = app.screen.of_bot()
        && unfolded
        && (app.state.open.as_ref())
            .and_then(|o| o.conversation.as_deref())
            .is_some_and(|open| {
                conversations::recent(&app.state.conversations, LISTED)
                    .iter()
                    .any(|c| c.id == open)
            });
    let state = nav::row_state(bot, app.state.unread.contains(&bot.id));
    let says = match state {
        RowState::Working => format!("{}, working", bot.name),
        RowState::Waiting => format!("{}, needs you", bot.name),
        RowState::Paused => format!("{}, paused", bot.name),
        RowState::Unread => format!("{}, new reply", bot.name),
        RowState::Idle => bot.name.clone(),
    };
    let filled = current && !listed;
    let own = app.pointed.as_deref() == Some(bot.id.as_str());
    let mut r = side_line(k, row_key.clone(), &says)
        .on_press_with(move |app: &mut App, act| {
            app.open_keeping_page(&id);
            if app.screen.of_bot() {
                act.focus(COMPOSER);
            }
        })
        .child(avatar(bot, AVATAR, k));
    r = r.child(name_text(
        &bot.name,
        current || state == RowState::Unread,
        k,
    ));
    // Only what is news stands at the row's end: a bot that is ready says nothing. Under the pointer
    // the row's buttons take its place, and it keeps its room there, so that nothing in the row
    // moves; who came with the keyboard reads it still, with the buttons after it.
    let pointed = own || app.palette.menu.as_deref() == Some(bot.id.as_str());
    let reached = pointed || keys_on(cx, bot);
    let says = match state {
        RowState::Working => Some(controls::stands(k, "Working…", false)),
        RowState::Waiting => Some(controls::stands(k, "Needs you", true)),
        RowState::Paused => Some(controls::stands(k, "Paused", false)),
        RowState::Unread => Some(controls::stands(k, "New reply", false).color(k.fg)),
        RowState::Idle => None,
    };
    let after = reached && !(pointed && says.is_some());
    // What goes is gone at once and what comes fades in, so that the two never lie on each other.
    r = r.children(says.map(|s| {
        if pointed {
            s.opacity(0.0)
        } else {
            s.animate(Motion::ease(FAST))
        }
    }));
    // Its browser profile stands there while there is no news, so that the name keeps its room.
    if state == RowState::Idle
        && !reached
        && let Some(profile) = nav::profile_badge(bot.browser_profile.as_deref())
    {
        r = r.child(
            controls::tag(k, &short(&profile), KitTone::Neutral)
                .key(format!("bot-profile-{}", bot.id)),
        );
    }
    if state == RowState::Working && !after {
        r = r.child(controls::beat(
            cx,
            el().key(format!("pulse-{}", bot.id))
                .size(SPACE_2, SPACE_2)
                .shrink(0.0)
                .radius(SPACE_1)
                .fill(if reached {
                    k.lit.with_alpha(0.0)
                } else {
                    k.lit
                }),
            0,
        ));
    }
    let folds = (!narrow(cx)).then_some(unfolded);
    if after {
        let buttons = if folds.is_some() { 2.0 } else { 1.0 };
        r = r.child(el().w(buttons * CONTROL_H_SMALL - SPACE_1).shrink(0.0));
    }
    // Its buttons are over the row, not in it, and the pointer on them is on the row.
    let (over, keys) = (bot.id.clone(), bot.id.clone());
    let line = lit(k, filled, col().key(format!("line-{}", bot.id)))
        .on_hover(move |app: &mut App, on| {
            if on {
                app.pointed = Some(over.clone());
            } else if app.pointed.as_ref() == Some(&over) {
                app.pointed = None;
            }
        })
        .on_key(move |app: &mut App, ev| {
            let on = ev.key == "ArrowRight";
            let turns = (on || ev.key == "ArrowLeft") && on != unfolded;
            if turns {
                bot_lists::set(app, &keys, on);
            }
            turns
        })
        .radius(RADIUS_M)
        .shrink(0.0)
        .child(order.item(cx, index, row_key.clone(), r))
        .child(row_buttons(app, cx, k, bot, folds, pointed));
    col()
        .key(format!("li-{}", bot.id))
        .shrink(0.0)
        .ease_height(controls::unfold())
        .child(line)
        .children(unfolded.then(|| talks(app, k, bot)).flatten())
}

/// Whether the person came to the row of `bot`, or to a button of it, with the keyboard. A press of
/// the pointer leaves the focus there too, and is no reason to keep the buttons once it is gone.
fn keys_on(cx: &Cx, bot: &Bot) -> bool {
    cx.focus_visible() && cx.focus_within(&format!("line-{}", bot.id))
}

/// How far a button in a row is from the row's edges, the same on each side.
const ROW_BUTTON_IN: f32 = (FIELD_H - CONTROL_H_SMALL) / 2.0;

/// The arrow at the end of a bot's row: it folds the bot's conversations away, or lists them.
fn fold_arrow(k: &Tokens, bot: &Bot, unfolded: bool) -> V {
    let id = bot.id.clone();
    el().key(format!("bot-fold-{}", bot.id))
        .role(Role::Button)
        .label(format!("Conversations of {}", bot.name))
        .expanded(unfolded)
        .size(CONTROL_H_SMALL, CONTROL_H_SMALL)
        .shrink(0.0)
        .center()
        .radius(RADIUS_M - ROW_BUTTON_IN)
        .hover_fill(k.bg_current)
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .on_press(move |app: &mut App| bot_lists::set(app, &id, !unfolded))
        .child(controls::chevron(unfolded, k.fg_muted))
}

/// The drag and the Alt+arrows of one list of bots, named `list`: the bot at `from` goes to where
/// the one at `to` is (`order_bots` keeps the order), among the bots of its own project or those in
/// no project.
fn reorder(app: &App, list: &str, members: &[usize]) -> Reorder<App> {
    let ids: Vec<String> = members
        .iter()
        .map(|&b| app.state.bots[b].id.clone())
        .collect();
    Reorder::new(
        format!("bots:{list}"),
        ids.len(),
        move |app: &mut App, from, to| {
            crate::palette::move_bot(app, &ids[from], to as i32 - from as i32);
        },
    )
}

/// `li.bot > .more`: the `⋯` at the row's end and, where its conversations can be listed (`folds`:
/// whether they are), the arrow after it. Drawn while the row is pointed at, has the focus, or the
/// menu is open. The menu has the one thing a bot's row can do: pause it, or let it work again.
fn row_buttons(app: &App, cx: &Cx, k: &Tokens, bot: &Bot, folds: Option<bool>, pointed: bool) -> V {
    let key = format!("bot-more-{}", bot.id);
    let open = app.palette.menu.as_deref() == Some(bot.id.as_str());
    let shown = pointed || keys_on(cx, bot);
    let toggle = bot.id.clone();
    let button = controls::icon(
        k,
        key.clone(),
        &format!("More actions: {}", bot.name),
        Glyph::Ellipsis,
        true,
        false,
    )
    .radius(RADIUS_M - ROW_BUTTON_IN)
    .hover_fill(k.bg_current)
    .expanded(open)
    .tip("More actions")
    .on_press(move |app: &mut App| {
        app.palette.menu = if app.palette.menu.as_deref() == Some(toggle.as_str()) {
            None
        } else {
            Some(toggle.clone())
        };
    });
    let trigger = controls::filled(button, open.then_some(k.bg_current));
    let mut place = row()
        .absolute()
        .top(0.0)
        .bottom(0.0)
        .right(ROW_BUTTON_IN)
        .align(Align::Center)
        // Lit by themselves, while the row under them stays lit.
        .hover_group()
        .child(trigger)
        .children(folds.map(|unfolded| fold_arrow(k, bot, unfolded)));
    if !shown {
        place = place.opacity(0.0);
    } else if pointed {
        place = place.animate(Motion::ease(FAST));
    }
    if open {
        let (id, paused) = (bot.id.clone(), bot.paused);
        let item = weft::MenuItem::new(if paused { "Resume" } else { "Pause" })
            .on_press(move |app: &mut App| crate::palette::pause(app, Some(&id), !paused));
        place = place.child(weft::menu(
            cx,
            format!("bot-menu-{}", bot.id),
            key,
            vec![item],
            |app: &mut App| app.palette.menu = None,
        ));
    }
    place
}

/// The quiet name of a part of the sidebar.
fn heading(name: &str, k: &Tokens) -> V {
    row()
        .h(FIELD_H)
        .pad_xy(SPACE_2, 0.0)
        .shrink(0.0)
        .align(Align::Center)
        .child(
            text(name)
                .role(Role::Heading)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg_muted),
        )
}

/// The sign of a sidebar row, in the room of a bot's face, so that every name stands on one edge.
fn side_sign(sign: V) -> V {
    row().w(AVATAR).shrink(0.0).center().child(sign)
}

/// A row of the sidebar that opens a page: its sign, its name, and how many need the person.
fn page_row(
    app: &App,
    k: &Tokens,
    key: &str,
    name: &str,
    glyph: Glyph,
    screen: Screen,
    needs: usize,
) -> V {
    let active = app.screen == screen;
    let says = match needs {
        0 => name.to_owned(),
        1 => format!("{name}, 1 needs you"),
        many => format!("{name}, {many} need you"),
    };
    side_row(k, key.to_owned(), &says, active)
        .on_press(move |app: &mut App| app.go(screen))
        .child(side_sign(sign_icon(
            glyph,
            if active { k.fg } else { k.fg_muted },
        )))
        .child(name_text(name, active, k))
        .children((needs > 0).then(|| {
            row()
                .key("needs-badge")
                .h(LEADING)
                .min_w(LEADING)
                .pad_xy(SPACE_1, 0.0)
                .shrink(0.0)
                .radius(RADIUS_PILL)
                .fill(k.lit)
                .center()
                .child(
                    controls::words(needs.to_string(), SIZE_SMALL, LEADING_SMALL, k.on_lit)
                        .weight(WEIGHT_STRONG),
                )
        }))
}

/// How many of a bot's conversations the sidebar lists; the header's chip has them all.
const LISTED: usize = 8;

/// `.talks`: a bot's conversations, the pinned first and then the newest, a few of them.
fn talks(app: &App, k: &Tokens, of: &Bot) -> Option<V> {
    let all = app.state.conversations_of(&of.id);
    if all.is_empty() {
        return None;
    }
    let open = (app.state.open.as_ref())
        .filter(|open| app.screen.of_bot() && open.bot == of.id)
        .and_then(|open| open.conversation.as_deref());
    let mut list = col()
        .key(format!("talks-{}", of.id))
        .shrink(0.0)
        .enter(controls::arrive())
        .exit(controls::arrive());
    for c in conversations::recent(all, LISTED) {
        let current = open == Some(c.id.as_str());
        let (bot, id) = (of.id.clone(), c.id.clone());
        list = list.child(
            side_row(
                k,
                format!("talk-{}", c.id),
                &if c.busy {
                    format!("{}, working", conversations::label(c))
                } else {
                    conversations::label(c).to_owned()
                },
                current,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &id);
                act.focus(COMPOSER);
            })
            .pad_edges(under_name())
            .child(
                name_text(conversations::label(c), current, k).color(if current {
                    k.fg
                } else {
                    k.fg_muted
                }),
            )
            .children(c.busy.then(|| controls::stands(k, "Working…", false))),
        );
    }
    let live = all.iter().filter(|c| !c.archived).count();
    if live > LISTED {
        let says = format!("All {live} conversations…");
        let bot = of.id.clone();
        list = list.child(
            side_row(k, format!("talks-all-{}", of.id), &says, false)
                .pad_edges(under_name())
                .on_press(move |app: &mut App| {
                    // The list of them all is the header's, which is of the open bot.
                    if app.state.open.as_ref().is_none_or(|o| o.bot != bot) {
                        app.open(&bot);
                    } else if !app.screen.of_bot() {
                        app.go(Screen::Chat);
                    }
                    app.toggle(Popover::Conversations);
                })
                .child(controls::words(&says, SIZE_SMALL, LEADING, k.fg_muted)),
        );
    }
    Some(list)
}

/// The room in a row whose words start where a bot's name does; the row itself is as wide as the
/// others.
fn under_name() -> Edges {
    Edges {
        top: 0.0,
        right: SPACE_2,
        bottom: 0.0,
        left: SPACE_2 + AVATAR + SPACE_2,
    }
}

/// The first thing in the sidebar: what opens the command palette, a row like the others.
fn search_row(k: &Tokens) -> V {
    side_row(k, "search".to_owned(), "Search and commands", false)
        .child(side_sign(
            weft::icon(weft::Builtin::Search)
                .size(ICON)
                .color(k.fg_muted)
                .el(),
        ))
        .child(name_text("Search", false, k))
        .child(controls::words("⌘K", SIZE_SMALL, LEADING, k.fg_muted))
        .on_press(|app: &mut App| crate::palette::open(app))
}

/// What the `+` over the sidebar makes: a bot, a project or a room.
const NEW_MENU: &str = "new-menu";

fn new_menu(app: &App, cx: &Cx, k: &Tokens) -> V {
    let open = app.forms.is_open(NEW_MENU);
    let button = controls::icon(
        k,
        "new",
        "New bot, project or room",
        Glyph::Plus,
        false,
        false,
    )
    .expanded(open)
    .on_press(|app: &mut App| app.forms.toggle(NEW_MENU));
    let list = open.then(|| {
        let items = vec![
            weft::MenuItem::new("New bot")
                .on_press_with(|app: &mut App, act| crate::palette::new_bot(app, act)),
            weft::MenuItem::new("New project…").on_press_with(|app: &mut App, act| {
                // What the dialog gives the focus back to.
                act.focus("new");
                crate::projects::ask_new(app);
            }),
            weft::MenuItem::new("New room…").on_press_with(|app: &mut App, act| {
                act.focus("new");
                crate::rooms::ask(app, None);
            }),
        ];
        weft::menu(cx, NEW_MENU, "new", items, |app: &mut App| {
            app.forms.set_open(NEW_MENU, false)
        })
    });
    row().shrink(0.0).child(button).children(list)
}

fn sidebar(app: &App, cx: &Cx, k: &Tokens) -> V {
    // Settings has the sidebar to itself: its pages, and the way back.
    if app.screen == Screen::Settings {
        return settings_side(app, k);
    }
    let state = &app.state;
    let lists = nav::sidebar(&state.bots, &state.projects);
    let mut parts = col().shrink(0.0).gap(SPACE_3);
    parts = parts.child(
        col()
            .shrink(0.0)
            .child(search_row(k))
            .child(page_row(
                app,
                k,
                "today",
                "Today",
                Glyph::Clock,
                Screen::Today,
                today::waiting(app),
            ))
            .child(page_row(
                app,
                k,
                "addons",
                "Add-ons",
                Glyph::Blocks,
                Screen::Addons,
                0,
            )),
    );
    if !app.rooms.list.is_empty() {
        parts = parts.child(col().shrink(0.0).child(heading("Rooms", k)).children(
            app.rooms.list.iter().map(|room| {
                let current =
                    app.screen.of_project() && app.project.as_deref() == Some(room.id.as_str());
                let id = room.id.clone();
                side_row(k, format!("room-row-{}", room.id), &room.name, current)
                    .on_press(move |app: &mut App| crate::rooms::open(app, &id))
                    .child(side_sign(sign_icon(
                        Glyph::CircleDot,
                        if current { k.fg } else { k.fg_muted },
                    )))
                    .child(name_text(&room.name, current, k))
            }),
        ));
    }
    // A project's name heads its bots, and opens its room.
    for (p, members) in &lists.projects {
        let project = &state.projects[*p];
        let order = reorder(app, &format!("project-{}", project.id), members);
        let id = project.id.clone();
        let current =
            app.screen.of_project() && app.project.as_deref() == Some(project.id.as_str());
        let head = side_row(k, format!("project-{}", project.id), &project.name, current)
            .on_press(move |app: &mut App| app.open_project(&id))
            .child(
                name_text(&project.name, true, k)
                    .font_size(SIZE_SMALL)
                    .color(if current { k.fg } else { k.fg_muted }),
            );
        parts = parts.child(
            col().shrink(0.0).child(head).children(
                members
                    .iter()
                    .enumerate()
                    .map(|(i, &b)| bot_row(app, cx, k, &state.bots[b], &order, i)),
            ),
        );
    }
    if !lists.loose.is_empty() {
        let order = reorder(app, "loose", &lists.loose);
        parts = parts.child(
            col().shrink(0.0).child(heading("Bots", k)).children(
                lists
                    .loose
                    .iter()
                    .enumerate()
                    .map(|(i, &b)| bot_row(app, cx, k, &state.bots[b], &order, i)),
            ),
        );
    }
    // Beside the window's own buttons, where the bar has room: it starts something new in the bot
    // that is open.
    let start = state.open.is_some().then(|| {
        controls::icon(
            k,
            "new-conversation",
            "New conversation",
            Glyph::NewConversation,
            false,
            false,
        )
        .on_press_with(|app: &mut App, act| {
            app.new_conversation();
            act.focus(COMPOSER);
        })
    });
    let rows = col()
        .key("sidebar")
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_2,
            bottom: SPACE_5,
            left: SPACE_2,
        })
        .child(parts);
    // A row that is only half in sight fades out: there is more to scroll. At the end the
    // padding under the last row is what the fade lies on.
    let rows = col().grow(1.0).h(0.0).child(rows);
    let rows = if glass::seen_through(k.bg_side) {
        glass::dissolve(rows, false, SPACE_5)
    } else {
        rows.child(
            el().absolute()
                .left(0.0)
                .right(0.0)
                .bottom(0.0)
                .h(SPACE_5)
                .linear_gradient(180.0, [(0.0, k.bg_side.with_alpha(0.0)), (1.0, k.bg_side)]),
        )
    };
    col()
        .fill(k.bg_side)
        .hover_group()
        // On the line of the window's buttons and of the head of the page. It moves the window too.
        .child(
            // Its buttons are lit by themselves: the chosen row keeps its fill meanwhile.
            row()
                .hover_group()
                .key("side-bar")
                .titlebar()
                .h(WINDOW_BAR_H)
                .shrink(0.0)
                .pad_xy(SPACE_2, 0.0)
                .align(Align::Center)
                .justify(Justify::End)
                .child(new_menu(app, cx, k))
                .children(start),
        )
        .child(rows)
        .child(side_foot(app, k))
}

/// The sidebar while Settings is shown: back to where the person came from, and the pages of
/// Settings, each a row like those of the app's pages.
fn settings_side(app: &App, k: &Tokens) -> V {
    let back = side_row(k, settings::BACK.to_owned(), "Back", false)
        .on_press(settings::back)
        .child(side_sign(sign_icon(Glyph::ChevronLeft, k.fg_muted)))
        .child(name_text("Back", false, k));
    let shown = app.settings.current.topic();
    let mut rows = col()
        .key("settings-nav")
        .role(Role::Group)
        .label("Settings pages")
        .shrink(0.0)
        .child(heading("Settings", k));
    for topic in settings::Topic::ALL {
        let current = topic == shown;
        rows = rows.child(
            side_row(
                k,
                format!("settings-nav-{}", topic.id()),
                topic.title(),
                current,
            )
            .checked(current)
            .on_press_with(move |app: &mut App, act| settings::show(app, act, topic.first()))
            .child(side_sign(sign_icon(
                topic.glyph(),
                if current { k.fg } else { k.fg_muted },
            )))
            .child(name_text(topic.title(), current, k)),
        );
    }
    col()
        .fill(k.bg_side)
        .hover_group()
        .child(row().key("side-bar").titlebar().h(WINDOW_BAR_H).shrink(0.0))
        .child(
            col()
                .key("sidebar")
                .grow(1.0)
                .h(0.0)
                .scroll_y()
                .pad_xy(SPACE_2, 0.0)
                .gap(SPACE_3)
                .child(back)
                .child(rows),
        )
}

/// The foot of the sidebar, in sight however long the list: Settings, and at its end the controls
/// for all bots with what their last press did over them. Each is one command: Resume all stands
/// beside the other while a bot is paused, and Pause all, once no bot is left to pause, says so and
/// cannot be pressed. It never turns into Resume, so a second press where the first was resumes
/// nothing.
fn side_foot(app: &App, k: &Tokens) -> V {
    let idle = !app.state.pages.saves.busy(crate::palette::PAUSE);
    let running = app.state.bots.iter().any(|b| !b.paused);
    let paused = app.state.bots.iter().any(|b| b.paused);
    // Each keeps the focus when its press turns it off.
    let quiet = |key: &str, label: &str, words: &str, on: bool, pause: bool| {
        controls::ghost(k, key.to_owned(), label, words, !on)
            .h(FIELD_H)
            .focus_when_disabled()
            .on_press(move |app: &mut App| crate::palette::pause(app, None, pause))
    };
    let pause = (!app.state.bots.is_empty()).then(|| {
        let (label, words) = if running {
            ("Pause all", "Pause all")
        } else {
            ("All bots paused", "All paused")
        };
        quiet("pause-all", label, words, idle && running, true)
    });
    let resume = paused.then(|| quiet("resume-all", "Resume all", "Resume all", idle, false));
    col()
        .key("side-foot")
        .shrink(0.0)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_2,
            bottom: SPACE_2,
            left: SPACE_2,
        })
        .children(today::pause_report(app).into_iter().map(|says| {
            text(says)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .pad_xy(SPACE_2, SPACE_1)
        }))
        .child(
            row()
                .align(Align::Center)
                .child(
                    page_row(
                        app,
                        k,
                        "settings",
                        "Settings",
                        Glyph::Gear,
                        Screen::Settings,
                        0,
                    )
                    .w(0.0)
                    .grow(1.0),
                )
                // Lit by themselves, as those of the bar are.
                .child(row().hover_group().children(resume).children(pause)),
        )
}

// ---- The sheet: the header, the conversation, the message box ----

fn sheet(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut s = col().key("sheet").grow(1.0).w(0.0).fill(k.bg);
    // The bar of a chat is the window's first bar, so what the window says goes under it.
    if let Some(head) = chat_bar(app, cx, k) {
        s = s.child(head);
    } else if narrow(cx) && cx.titlebar_inset().height > 0.0 {
        // With no sidebar beside it the sheet has the window's own buttons on it.
        s = s.child(el().key("sheet-bar").titlebar().h(WINDOW_BAR_H).shrink(0.0));
    }
    let start = app.shell.start;
    let other_build =
        start == Start::Restarting || (app.bridge().refused() && start != Start::Launching);
    if other_build {
        s = s.child(other_build_banner(app, k));
    } else if !app.connected() {
        s = s.child(note("Connecting to the service…", k));
    }
    if (other_build || !app.connected())
        && let Some(why) = &app.shell.service_note
    {
        s = s.child(note(why, k).key("service-note"));
    }
    if let Some(error) = &app.state.error {
        s = s.child(banner(error, k));
    }
    if let Some((notice, dismiss_key)) = app.version_notice() {
        s = s.child(version_banner(&notice, dismiss_key, k));
    }
    s = s.children(crate::meeting::signs(app, k));
    match app.screen {
        // With no model to answer with, the first screen is the card that gets one.
        Screen::Today if crate::first_run::showing(app) => {
            return s.child(crate::first_run::body(cx, app, k));
        }
        Screen::Today => return s.child(today::view(app, cx, k)),
        Screen::Usage => return s.child(crate::usage::view(app, cx, k)),
        Screen::Kept => return s.child(crate::kept::view(app, cx, k)),
        Screen::Week => return s.child(crate::week::view(app, cx, k)),
        Screen::Several => return s.child(crate::several::view(app, cx, k)),
        Screen::Settings => {
            let topic = app.settings.current.topic();
            return s
                .child(plain_header(
                    app,
                    cx,
                    k,
                    topic.title(),
                    topic.line(),
                    Vec::new(),
                ))
                .child(settings::screen(app, cx, k));
        }
        Screen::Addons => return s.child(addons::screen(app, cx, k)),
        Screen::NewBot => {
            return s
                .child(plain_header(
                    app,
                    cx,
                    k,
                    "New bot",
                    "Start from a card, or write your own.",
                    Vec::new(),
                ))
                .child(crate::newbot::body(app, cx, k));
        }
        Screen::Projects => {
            return s
                .child(plain_header(
                    app,
                    cx,
                    k,
                    "Projects",
                    "Folders that bots work on together.",
                    vec![crate::projects::new_button(k)],
                ))
                .child(crate::projects::body(app, cx, k));
        }
        screen if screen.of_project() => {
            return match app.project() {
                Some(project) => s.child(crate::room::body(app, cx, k, project)),
                None => s.child(note("Loading…", k)),
            };
        }
        // The chat, whatever page of the bot is in the panel beside it.
        _ => {}
    }
    let Some(bot) = app.bot() else {
        if app.state.open.is_some() {
            return s.child(note("Loading…", k));
        }
        // What bots there are is not known, and none can be made: the line above says why.
        if !app.connected() {
            return s;
        }
        return s.child(crate::first_run::body(cx, app, k));
    };
    // The find bar's place is there without it, so that opening or closing it does not shift the
    // composer's sibling position in the sheet and drop its focus on reconcile.
    let mut s = s.child(
        col()
            .key("find-place")
            .shrink(0.0)
            .children(talk::find_bar(app, k)),
    );
    s = s.children(crate::mail::banner(app, k, &bot.id));
    if let Some(path) = &app.state.saved {
        s = s.child(
            col()
                .key("saved")
                .pad_xy(SPACE_5, SPACE_2)
                .shrink(0.0)
                .child(lists::saved(path, k)),
        );
    }
    s = s.child(conversation(app, cx, k));
    // What the bot asks, and what waits, is between the conversation and the message box, in the
    // column's width. The box keeps its place in the sheet whether there is any or not, so that the
    // focus in it is not lost when a question comes.
    // What comes and goes in it eases its height, and the conversation moves up and down with
    // it; another conversation's is as high as it is at once.
    let mut waiting = col()
        .key(format!("asks-{}", rows_key(app)))
        .shrink(0.0)
        // Two tiles in it are as far apart as the last is from the message box.
        .gap(SPACE_1)
        .ease_height(controls::unfold());
    let lane = THREAD_W;
    for q in &app.state.questions {
        waiting = waiting.child(
            col()
                .key(format!("ask-{}", q.question))
                .enter(controls::arrive())
                .exit(controls::arrive())
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, ask::card(cx, app, q, None, true, true, k))),
        );
    }
    waiting = waiting.children(crate::shell::keychain_notice(app, k).map(|b| column_in(lane, b)));
    waiting = waiting.children(crate::shell::models_notice(app, k).map(|b| column_in(lane, b)));
    waiting =
        waiting.children(crate::first_run::chat_banner(app, k, bot).map(|b| column_in(lane, b)));
    waiting = waiting.children(crate::shell::dictation_error(app, k).map(|e| column_in(lane, e)));
    waiting = waiting.children(voice_error_notice(app, k).map(|e| column_in(lane, e)));
    waiting = waiting.children(talk::banner(app, k, bot));
    waiting = waiting.children(talk::browser_banner(app, k, bot));
    // The offer waits for a quiet moment.
    if app.state.questions.is_empty() && !bot.paused && !bot.browser_taken && !bot.recording {
        waiting = waiting.children(crate::quick_ask::offer(app, k).map(|b| column_in(lane, b)));
    }
    waiting = waiting.children(talk::ephemeral_banner(app, k));
    if let Some(paused_queue) = ask::queue_paused_banner(app, k) {
        waiting = waiting.child(
            col()
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, paused_queue)),
        );
    }
    if !app.state.queue.is_empty() {
        waiting = waiting.child(column_in(lane, ask::queue(&app.state.queue, k)));
    }
    if let Some(turn_undo) = changes::turn_undo_panel(app, k) {
        waiting = waiting.child(
            col()
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, turn_undo)),
        );
    }
    // The page of the routines shows the one that was opened there.
    if app.screen != Screen::Routines
        && let Some(strip_panel) = crate::filmstrip::panel(app, cx, k)
    {
        waiting = waiting.child(
            col()
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, strip_panel)),
        );
    }
    if app.dropping {
        waiting = waiting.child(column_in(
            lane,
            text(ATTACH_KINDS)
                .key("drop-kinds")
                .role(Role::Status)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .pad_xy(0.0, SPACE_1),
        ));
    }
    if app.state.compacted {
        waiting = waiting.child(column_in(
            lane,
            text(
                "Done: the bot keeps the last four messages as they are and a summary of anything older. The chat here is unchanged.",
            )
            .key("compacted")
            .role(Role::Status)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted)
            .pad_xy(0.0, SPACE_1),
        ));
    }
    if let Some(later) = later::chips(app, k, lane) {
        waiting = waiting.child(column_in(lane, later));
    }
    if let Some(strip) = live_strip::view(app, cx, bot, k) {
        waiting = waiting.child(
            col()
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, strip)),
        );
    }
    // Next to the message box, which it is written beside.
    if let Some(aside) = talk::aside_card(app, cx, k) {
        waiting = waiting.child(
            col()
                .key("aside-place")
                .enter(controls::arrive())
                .exit(controls::arrive())
                .shrink(0.0)
                .pad_xy(0.0, SPACE_1)
                .child(column_in(lane, aside)),
        );
    }
    s = s
        .child(col().key("asks").shrink(0.0).child(waiting))
        .child(composer(app, cx, k, bot));
    if starters::fresh(app) {
        s = s.child(starters::foot(app, cx, k, lane, &bot.id));
    }
    s = s.children(
        crate::routines::over_chat(app, cx, k, bot)
            .into_iter()
            .flatten(),
    );
    // "Teach <bot> a task…" and its review.
    s = s.children(crate::sheet::view(app, cx, k));
    // Files held over the chat land in the message box (`onDrop` of `.chat`).
    s.on_drop(|app: &mut App, ev| app.dropped(ev))
}

/// `.note`: what is loading, or what to do, in a quiet line.
pub(crate) fn note(words: &str, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        text(words)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted),
    )
}

/// `.banner.error`: the service refused a request; its Dismiss button puts it away.
fn banner(error: &str, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        controls::banner(k, error, true)
            .key("error")
            .role(Role::Alert)
            .label(error)
            .child(
                controls::ghost(
                    k,
                    "error-dismiss".to_owned(),
                    "Dismiss error",
                    "Dismiss",
                    false,
                )
                .on_press(|app: &mut App| app.state.error = None),
            ),
    )
}

/// `.banner.actions`: the service that runs does not take this window, and what gets one that does.
fn other_build_banner(app: &App, k: &Tokens) -> V {
    let start = app.shell.start;
    let what = match (&app.shell.bundle, start) {
        (_, Start::Restarted) => "The service was restarted. Now quit Bate and open it again.",
        (Some(_), _) => {
            "Restarting starts this window's own service; bots that are working will stop."
        }
        (None, _) => "Start the window and the service from the same build.",
    };
    let says = format!("{} {what}", crate::shell::OTHER_BUILD);
    const WORDS: &str = "Restart service";
    let restart = app.shell.bundle.as_ref().map(|_| {
        if start == Start::Restarting {
            controls::busy(k, "service-restart", WORDS, true)
        } else {
            controls::action(k, "service-restart", WORDS, Kind::Fill, true, true)
                .on_press(crate::shell::restart_service)
        }
    });
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        controls::banner(k, &says, true)
            .key("other-build")
            .role(Role::Alert)
            .label(says.clone())
            .children(restart),
    )
}

/// `.banner.actions`: the window and service are on different versions; Dismiss hides it for
/// this version pair.
fn version_banner(notice: &str, dismiss_key: String, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        controls::banner(k, notice, false)
            .key("version-mismatch")
            .role(Role::Status)
            .label(notice)
            .child(
                controls::small(
                    k,
                    "version-mismatch-dismiss".to_owned(),
                    "Dismiss version notice",
                    "Dismiss",
                    false,
                )
                .on_press(move |app: &mut App| {
                    app.dismissed_version = Some(dismiss_key.clone());
                }),
            ),
    )
}

/// The bar of the chat or the Room that is shown; none on another screen, or before it is known.
fn chat_bar(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    if app.screen.of_bot() {
        return app.bot().map(|bot| header(app, cx, bot, k));
    }
    let project = app.project().filter(|_| app.screen.of_project())?;
    Some(if crate::rooms::is_room(&project.id) {
        crate::rooms::header(app, cx, k, project)
    } else {
        pages::project_header(app, cx, k, project)
    })
}

/// The header of a page that is no chat.
fn plain_header(app: &App, cx: &Cx, k: &Tokens, title: &str, line: &str, trailing: Vec<V>) -> V {
    pages::header(
        app,
        cx,
        k,
        pages::page_title(k, title),
        pages::line(k, line),
        trailing,
        None,
    )
}

/// The least room of a page whose header names the bot's project.
const CRUMB_ROOM: f32 = 560.0;
/// The least room of a page whose header says how the bot stands.
const STATE_ROOM: f32 = 480.0;

/// The bar of a bot's chat: the project's name before the bot's face and name, how the bot stands
/// beside them, and at its end the conversation's chip.
pub(crate) fn header(app: &App, cx: &Cx, bot: &Bot, k: &Tokens) -> V {
    let mut who = row().align(Align::Center).min_w(0.0);
    // The list beside it already says whose project the bot is in.
    // Beside a pane the page can be too short for more than the bot's name and the list's chip.
    let room = page_room(app, cx);
    if let Some(project) = (bot.project.as_ref()).filter(|_| narrow(cx) && room >= CRUMB_ROOM) {
        who = who.child(crate::projects::crumb(k, project));
    }
    who = who.child(pages::title(
        k,
        &bot.name,
        // The face the person talks to looks at the pointer; those in a list hold still.
        Some(
            mascot_tile(bot, AVATAR_CHAT, k, Alive::LOOKING)
                .unwrap_or_else(|| avatar(bot, AVATAR_CHAT, k)),
        ),
    ));
    let stands = match nav::row_state(bot, app.state.unread.contains(&bot.id)) {
        RowState::Working => "Working…",
        RowState::Waiting => "Waiting for you",
        RowState::Paused => "Paused",
        RowState::Unread | RowState::Idle => "Ready",
    };
    let mut trailing = Vec::new();
    if let Some(profile) = nav::profile_badge(bot.browser_profile.as_deref()) {
        trailing.push(
            profile_pill_button("header-browser-profile".to_owned(), &short(&profile), k)
                .tip(format!("Browser profile: {profile} — click to switch"))
                .on_press(|app: &mut App| {
                    crate::palette::open_with_query(app, "Switch browser profile");
                }),
        );
    }
    if let Some(chip) = lists::conversation_chip(app, k) {
        trailing.push(chip.on_press(|app: &mut App| app.toggle(Popover::Conversations)));
    }
    pages::bar(
        app,
        cx,
        k,
        who,
        (room >= STATE_ROOM).then(|| pages::line(k, stands)),
        trailing,
    )
}

// ---- The conversation ----

/// The key of the conversation's list of rows: `Act::scroll_to_row` names it.
pub(crate) fn rows_key(app: &App) -> String {
    let open = app.state.open.as_ref();
    format!(
        "rows-{}-{}",
        open.map_or("", |o| o.bot.as_str()),
        open.and_then(|o| o.conversation.as_deref()).unwrap_or("")
    )
}

/// What a row that is not built is taken to be high, in px.
const ROW_GUESS: f32 = 40.0;
/// The words of a line in the column, about, for a guess at how many lines a text takes.
const GUESS_LINE: f32 = 90.0;

/// About how high row `item` is, from its words: the lines they take and the room round them. A
/// guess for the rows far from the view (the length of the scroll bar, where `scroll_to_row` puts
/// a row that is not built); a row that is built is measured, and the guess is let go of.
fn row_estimate(item: &Shown) -> f32 {
    let lines = |text: &str| -> f32 {
        text.split('\n')
            .map(|line| (line.chars().count() as f32 / GUESS_LINE).ceil().max(1.0))
            .sum()
    };
    match item {
        // Another bot's prompt is a short closed card, however long its text.
        Shown::Item(Item::User(said)) if crate::handover::carried(&said.nonce).is_some() => {
            ROW_GUESS
        }
        Shown::Item(Item::User(said)) => {
            lines(&said.text) * text_size::of(LEADING_BUBBLE) + 2.0 * SPACE_5
        }
        Shown::Item(Item::Reply { text, .. }) => {
            lines(text) * text_size::of(LEADING_CHAT) + SPACE_5
        }
        _ => ROW_GUESS,
    }
}

fn conversation(app: &App, cx: &Cx, k: &Tokens) -> V {
    if starters::fresh(app)
        && let Some(bot) = app.bot()
    {
        return starters::greeting(app, k, bot);
    }
    let count = app.shown.len();
    let key = rows_key(app);
    // Where the person reads is what the log's scroll view says (`talk::scrolled`).
    // The rows are keyed by the item they show, not by their place, so that a page of older ones put
    // in front of them leaves the rows that were read, their measured heights and the place of
    // the view where they were: weft follows the first row that is built.
    let ids: Vec<i64> = app.shown.iter().map(Shown::id).collect();
    let log = col()
        .key(LOG)
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .stick_to_end()
        .on_scroll(|app: &mut App, view| talk::scrolled(app, view))
        .selectable()
        .child(
            list(
                key.clone(),
                count,
                move |i| ids[i],
                |app: &App, cx: &Cx, i| message(app, cx, i),
            )
            .estimate({
                let guesses: Vec<f32> = app.shown.iter().map(row_estimate).collect();
                move |i| guesses.get(i).copied().unwrap_or(ROW_GUESS)
            })
            .row_text(|app: &App, i| row_text(app, i))
            .on_visible_rows(crate::call_pictures::built),
        )
        // After the list, not a row of it: a row that is built does not play how it comes in.
        .children(working_row(app, cx, k));
    // Each conversation has a scroll view of its own, which starts at its end: the place the
    // last one was read at is not shown for a frame.
    // What is scrolled up dissolves under the header, which has no line of its own: without this
    // the letters are cut in two in the middle of the sheet.
    let above = cx.scroll(LOG).is_some_and(|seen| seen.offset.y > 0.5);
    let log = col()
        .key(format!("log-{key}"))
        // Another conversation comes in as one thing: its rows are there when it is built.
        .enter(controls::arrive())
        .grow(1.0)
        .h(0.0)
        .child(log);
    if above && glass::seen_through(k.bg) {
        return glass::dissolve(log, true, SPACE_5);
    }
    log.children(above.then(|| {
        weft_kit::Fade::new(weft_kit::FadeEdge::Top)
            .size(SPACE_5)
            .base(k.bg)
            .build(cx)
    }))
}

/// What a row says as plain text, for a copy that reaches a row that is not built.
fn row_text(app: &App, i: usize) -> String {
    match app.shown.get(i) {
        Some(Shown::Item(Item::User(said))) => {
            crate::handover::plain(app, &said.nonce).unwrap_or_else(|| said.text.clone())
        }
        Some(Shown::Item(Item::Reply { text, .. })) => text.clone(),
        Some(Shown::Item(Item::Thinking { text, .. })) => text.clone(),
        Some(Shown::Item(Item::Steered { text, .. })) => format!("You steered: {text}"),
        Some(Shown::Run { parts, .. }) => run_words(&chat::describe(parts, false, false)),
        Some(Shown::Handover { call, .. }) => {
            let arg = |name| {
                call.args
                    .get(name)
                    .and_then(chat::Json::as_str)
                    .unwrap_or("")
            };
            format!("Asked {}: {}", arg("bot"), arg("text"))
        }
        Some(Shown::Helpers { parts, .. }) => chat::helpers(parts)
            .iter()
            .map(|h| h.task)
            .collect::<Vec<_>>()
            .join("\n"),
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
    let took = turn_took(app, i);
    let latest = i + 1 == app.shown.len();
    let live = app.working() && latest;
    // A message that arrives fades in; one built as it is scrolled to does not play this. The
    // entry of a message sent here takes the place of what was shown since it went.
    let seen =
        matches!(item, Shown::Item(Item::User(said)) if said.id > 0 && app.sent_here(&said.nonce));
    let mut inner = col().gap(SPACE_1).pad_xy(0.0, SPACE_2);
    if !seen {
        inner = inner.enter(crate::controls::arrive());
    }
    let mut person = false;
    let marked = app.talk.find.marked == Some(item.id());
    let mut ringed = false;
    // The first thing the bot did in a turn: who speaks is said there, and how long it took.
    let first_of_turn = matches!(
        i.checked_sub(1).and_then(|before| app.shown.get(before)),
        Some(Shown::Item(Item::User(_)))
    );
    if first_of_turn && !matches!(item, Shown::Item(Item::User(_))) {
        if let Some(bot) = app.bot() {
            inner = inner.role(Role::Group).label(bot.name.clone());
        }
        // A run of calls says it on its own row.
        if let Some(took) = took
            .as_deref()
            .filter(|_| !matches!(item, Shown::Run { .. }))
        {
            inner = inner.child(controls::words(
                format!("Took {took}"),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ));
        }
    }
    // Nothing the bot said or did comes after: only how the turn ended.
    let newest = app.shown[i + 1..].iter().all(|later| {
        !matches!(
            later,
            Shown::Item(Item::User(_) | Item::Reply { .. })
                | Shown::Run { .. }
                | Shown::Plan { .. }
                | Shown::Handover { .. }
                | Shown::Helpers { .. }
        )
    });
    // A prompt another bot caused is a card of its own, never a message of the person's.
    let from_bot = match item {
        Shown::Item(Item::User(said)) => crate::handover::prompt(app, &k, said.id, &said.nonce),
        _ => None,
    };
    match item {
        Shown::Item(Item::User(_)) if from_bot.is_some() => inner = inner.children(from_bot),
        Shown::Item(Item::User(said)) => {
            person = true;
            inner = inner.role(Role::Group).label("You").pad_edges(Edges {
                top: SPACE_2,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            });
            ringed = marked && !chat::attached(&said.text).0.is_empty();
            for c in user_message(app, cx, said, ringed, &k) {
                inner = inner.child(c);
            }
        }
        Shown::Item(Item::Reply { id, text }) => {
            let mut buttons = vec![
                copy_button(
                    format!("copy-reply-{id}"),
                    "Copy the reply",
                    text.clone(),
                    &k,
                ),
                read_button(app, *id, text, &k),
            ];
            if !live {
                buttons.extend(crate::table_view::button(app, *id, text, &k));
            }
            buttons.extend(crate::kept::button(app, *id, &k));
            let actions = tray(buttons);
            let mut said = reply(app, cx, *id, text);
            // Not while it is being written.
            if !live {
                said = said.selection_action("Comment", talk::passage::comment);
            }
            inner = (inner.child(said)).children(crate::kept::ribbon(app, *id, &k));
            // The newest reply's actions are under it, to be seen. While it is still being
            // written the dots under it hold about that room. An older one's lie over its
            // end while it is pointed at, so that reading is not broken by a row of buttons.
            inner = inner.child(if newest && !live {
                actions.align_self(Align::Start).margin_start(-TRAY_IN)
            } else {
                let over = (actions.absolute().bottom(0.0).right(0.0))
                    .fill(k.bg_soft)
                    .animate(Motion::ease(FAST));
                // The menu of its tables hangs from it.
                if app.tables.menu_is_open(*id) {
                    over
                } else {
                    over.show_on_hover()
                }
            });
        }
        Shown::Run { id, parts } => {
            inner = inner.child(run(app, cx, (i, *id, parts), took, live, &k));
        }
        Shown::Plan { id, steps } => inner = inner.child(plan(*id, steps, &k)),
        Shown::Handover { call, .. } => {
            let going = live || (call.output.is_none() && turn_runs(app, i));
            inner = inner.child(crate::handover::row(app, &k, call, going));
        }
        Shown::Helpers { id, parts } => {
            let waits = parts
                .iter()
                .any(|p| matches!(p, Part::Tool(c) if c.output.is_none()));
            let going = live || (waits && turn_runs(app, i));
            let room = column_room(app, cx) - 2.0 * SPACE_3;
            inner = inner.child(crate::handover::helpers(
                app, cx, &k, *id, parts, going, room,
            ));
        }
        Shown::Item(item) => {
            // What the service says after a turn's end leaves that end the newest.
            let newest = (app.shown.iter().skip(i + 1))
                .all(|later| matches!(later, Shown::Item(Item::Notice { .. })));
            inner = inner.child(line(cx, app, item, newest, &k));
        }
    }
    inner = inner.children(crate::made_pictures::under(
        app,
        cx,
        i,
        column_room(app, cx),
        &k,
    ));
    if let Some(files) = crate::turn_files::chips(app, i, &k) {
        inner = inner.child(files);
    }
    if let Some(kept) = crate::meeting::kept_row(app, i, &k) {
        inner = inner.child(kept);
    }
    // The person's words have the ring on their bubble.
    if marked && !ringed {
        inner = inner.child(talk::marked(&k, SPACE_2, RADIUS_M));
    }
    let frame = column(inner);
    if person {
        // A message of the person's starts a turn: more room above it.
        return col().child(el().h(SPACE_4).shrink(0.0)).child(frame);
    }
    frame
}

/// The conversation's column: as wide as the sheet leaves room for up to `THREAD_W`, in the middle
/// of the room, with the sheet's padding at its two edges.
pub(crate) fn column(inner: V) -> V {
    column_in(THREAD_W, inner)
}

/// `column`, `lane` wide at most: the column of a fresh conversation is a page's.
pub(crate) fn column_in(lane: f32, inner: V) -> V {
    col()
        .align(Align::Center)
        .pad_xy(SPACE_5, 0.0)
        .child(inner.w_full().max_w(lane))
}

/// How long the turn took, when `shown[i]` is the first thing the bot did in it.
fn turn_took(app: &App, i: usize) -> Option<String> {
    match app.shown.get(i.checked_sub(1)?)? {
        Shown::Item(Item::User(Said {
            took: Some(took), ..
        })) => Some(times::took(*took)),
        _ => None,
    }
}

/// The most of the column the person's words take.
const SAID_SHARE: f32 = 0.75;

/// What the person said: a bubble of the mark's night at the column's end. `folded` cuts a long one.
pub(crate) fn said_bubble(typed: &str, room: f32, past: bool, folded: bool, k: &Tokens) -> V {
    let words = text(typed.to_owned())
        .font_size(text_size::of(SIZE_BUBBLE))
        .line_height(text_size::of(LEADING_BUBBLE))
        .color(k.on_bubble_user);
    let mut words = col().clip().child(words);
    if folded {
        words = words.h(text_size::of(BUBBLE_FOLDED_H));
    }
    col()
        .align_self(Align::End)
        .max_w(room * SAID_SHARE)
        .pad_xy(SPACE_3, SPACE_2)
        .radius(RADIUS_BUBBLE)
        .fill(k.bubble_user)
        .opacity(if past { 0.5 } else { 1.0 })
        .child(words)
}

/// Where the person writes, on the column, with room under it when it is the `last` of the sheet.
pub(crate) fn foot(boxed: V, last: bool) -> V {
    col()
        .shrink(0.0)
        .child(column(boxed))
        .child(el().h(if last { SPACE_4 } else { 0.0 }).shrink(0.0))
}

fn user_message(app: &App, cx: &Cx, said: &Said, ringed: bool, k: &Tokens) -> Vec<V> {
    let (typed, files) = chat::attached(&said.text);
    let long = chat::is_long(typed);
    let whole = app.whole.get(&said.id).copied().unwrap_or(false);
    let mut out = Vec::new();
    if !files.is_empty() {
        out.push(
            wrap_row()
                .align_self(Align::End)
                .gap(SPACE_1)
                .line_gap(SPACE_1)
                .children(
                    files
                        .iter()
                        .enumerate()
                        .map(|(n, path)| file_chip(cx, format!("file-{}-{n}", said.id), path, k)),
                ),
        );
    }
    let more = long.then(|| {
        let id = said.id;
        row()
            .key(format!("whole-{id}"))
            .align_self(Align::End)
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
            )
    });
    // `.item .meta`: what can be done with it, and when it was said, while it is pointed at.
    // One that is still on its way can only be copied.
    let busy = !app.free();
    let on_its_way = said.id < 0;
    let mut actions = row().child(copy_button(
        format!("copy-{}", said.id),
        "Copy the message",
        said.text.clone(),
        k,
    ));
    if said.own && said.took.is_some() && !said.past {
        let words = said.text.clone();
        actions = actions.child(
            controls::tool(
                k,
                format!("routine-{}", said.id),
                "Make this a routine",
                Glyph::CalendarClock,
                false,
            )
            .tip("Make this a routine: the bot gets this message on a schedule you choose")
            .on_press(move |app: &mut App| crate::routines::from_message(app, &words)),
        );
    }
    // Retry, Edit and Fork go back in the conversation: not past what it has been taken back to,
    // not for an installed agent's, and not to what came in with an import.
    if !said.past && !on_its_way && app.can_go_back() && !said.nonce.starts_with("imported-") {
        let (id, nonce) = (said.id, said.nonce.clone());
        let words = said.text.clone();
        let (retry, edit, fork) = (
            (nonce.clone(), words.clone()),
            (nonce.clone(), words.clone()),
            (nonce, words),
        );
        actions = actions
            .children((!said.only_reads).then(|| {
                controls::tool(k, format!("retry-{id}"), "Retry", Glyph::Retry, busy)
                    .tip("Retry: send it again")
                    .on_press(move |app: &mut App| app.retry(&retry.0, &retry.1))
            }))
            .child(
                controls::tool(k, format!("edit-{id}"), "Edit", Glyph::Pencil, busy)
                    .on_press_with(move |app: &mut App, act| app.edit(&edit.0, &edit.1, act)),
            )
            .child(
                controls::tool(k, format!("fork-{id}"), "Fork", Glyph::Fork, busy)
                    .tip(
                        "Fork: a new conversation from before this message; this one stays as it is",
                    )
                    .on_press(move |app: &mut App| app.fork(&fork.0, &fork.1)),
            );
    }
    let mut meta = row()
        .h(CONTROL_H_SMALL)
        .gap(SPACE_1)
        .align(Align::Center)
        .shrink(0.0)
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
    if !typed.is_empty() {
        out.push(
            said_bubble(typed, column_room(app, cx), said.past, long && !whole, k)
                .key(format!("said-{}", said.id))
                .children(ringed.then(|| talk::marked(k, 0.0, RADIUS_BUBBLE))),
        );
    }
    out.extend(more);
    // Under the bubble, in the room there is before the answer.
    out.push(meta.align_self(Align::End));
    out
}

/// A file that went with a message, by its name; the whole path is shown to whoever points at it
/// or comes to it with the keyboard.
fn file_chip(cx: &Cx, key: String, path: &str, k: &Tokens) -> V {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = crate::reveal::mark_plain(name);
    row()
        .key(key.clone())
        .focusable()
        .focus_ring(k.accent)
        .children(controls::focus_words(
            cx,
            k,
            &key,
            &crate::reveal::mark_plain(path),
        ))
        .role(Role::Group)
        .label(format!("Attached file {name}"))
        .gap(SPACE_2)
        .align(Align::Center)
        .h(CONTROL_H_SMALL)
        .max_w(THREAD_W / 2.0)
        .pad_xy(SPACE_2, 0.0)
        .radius(RADIUS_M)
        .fill(k.fill())
        .tip(crate::reveal::mark_plain(path))
        .child(sign(Glyph::FileText, 14.0, k.fg_muted))
        .child(
            text(name)
                .max_lines(1)
                .shrink(1.0)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg),
        )
}

/// Copy, a control wide, quiet until pointed at.
fn copy_button(key: String, label: &str, words: String, k: &Tokens) -> V {
    controls::tool(k, key, label, Glyph::Copy, false)
        .on_press_with(move |_: &mut App, act| act.copy(words.clone()))
}

/// How far the first sign of a tray is from its start.
const TRAY_IN: f32 = SPACE_0 + (CONTROL_H_SMALL - ICON) / 2.0;

/// `.item > .actions`: what can be done with a reply, in a row.
fn tray(buttons: Vec<V>) -> V {
    row().pad(SPACE_0).radius(RADIUS_M).children(buttons)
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
pub(crate) fn reply(app: &App, cx: &Cx, id: i64, words: &str) -> V {
    let mut all = app.markdown.borrow_mut();
    let md = all.get(id, || {
        weft_md::Markdown::new()
            .key(format!("m{id}"))
            .style(MARKDOWN)
            // The words of a reply that is being written step in, as they come in lumps.
            .reveal(true)
            .on_link(|app: &mut App, act, url| {
                match (crate::pane::in_folder(url), app.bot().map(|b| b.id.clone())) {
                    // Of another bot than the open one: its chat opens it.
                    (Some(_), _) if app.screen == crate::app::Screen::Several => {}
                    (Some(path), Some(bot)) => crate::pane::open_file(app, &bot, &path),
                    _ => open_link(act, url),
                }
            })
    });
    let have = md.source().len();
    if md.source() != words {
        if words.len() >= have && words.is_char_boundary(have) && words.starts_with(md.source()) {
            md.push_str(&words[have..]);
        } else {
            md.set(words);
        }
    }
    text_size::read(cx, |cx| md.view(cx))
}

/// `.item.working`: under the last message while the bot works. A bot with a mascot is there
/// itself, thinking, or speaking as its reply arrives (also beside a run of calls, which says in
/// words that it works); any other has three dots and a word.
fn working_row(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let says = app.show_working().then_some("Working…");
    let live = app
        .bot()
        .filter(|_| app.working() && app.state.questions.is_empty());
    let state = match app.shown.last() {
        Some(Shown::Item(Item::Reply { .. })) => MascotState::Speaking,
        _ => MascotState::Thinking,
    };
    let alive = Alive {
        state,
        reduced: cx.reduced_motion(),
        follows: true,
    };
    let inner = match live.and_then(|bot| mascot_tile(bot, avatars::MASCOT_SIDE, k, alive)) {
        Some(face) => row()
            .key("working-mascot")
            .role(Role::Status)
            .label("Working…")
            .gap(SPACE_2)
            .align(Align::Center)
            .child(face)
            .children(says.map(|says| {
                text(says)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg_muted)
            })),
        None => working(cx, k, says?),
    };
    Some(column(col().pad_xy(0.0, SPACE_2).child(inner)))
}

/// The three dots with `says`: something is being written.
pub(crate) fn working(cx: &Cx, k: &Tokens, says: &str) -> V {
    row()
        .role(Role::Status)
        .label(says)
        .gap(SPACE_1)
        .align(Align::Center)
        .h(LEADING)
        .child(row().gap(SPACE_1).children((0..3).map(|n| {
            let dot = el()
                .key(format!("working-dot-{n}"))
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(k.fg_muted);
            controls::beat(cx, dot, n)
        })))
        .child(
            text(says)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg_muted),
        )
}

/// The bot's plan: weft's reasoning card with its steps, open.
fn plan(id: i64, steps: &[chat::Step], k: &Tokens) -> V {
    let steps: Vec<_> = steps
        .iter()
        .map(|s| match s.status {
            Status::Done => weft_kit::ReasoningStep::done(s.step.clone()),
            // The kit's mark of an active step pulses at the screen's rate for as long as it is
            // drawn, so the step being done says so in words instead.
            Status::InProgress => weft_kit::ReasoningStep::pending(s.step.clone()).duration("Now"),
            Status::Pending => weft_kit::ReasoningStep::pending(s.step.clone()),
        })
        .collect();
    controls::kit_cx(k.scheme, |cx| {
        weft_kit::ReasoningCard::new(format!("plan-{id}"), "Plan", "")
            .steps(steps)
            .open(true)
            .bare(true)
            .build(cx)
    })
    // The card of a question, a brief and a routine: a tone and no line.
    .pad_xy(SPACE_1, SPACE_1)
    .radius(RADIUS_L)
    .fill(k.bg_card)
}

/// At most `SHOWN_CHARS` of a text, with a mark where it was cut.
fn bounded(words: &str) -> String {
    match words.char_indices().nth(SHOWN_CHARS) {
        Some((at, _)) => format!("{}…", &words[..at]),
        None => words.to_owned(),
    }
}

/// The lines of a call's detail that show before it is asked for whole.
const HELD_LINES: usize = 10;
/// How high a line is in weft's code block when it is held (each is drawn as low as its words),
/// and the room over the first.
const CODE_LINE: f32 = 16.0;
const CODE_PAD: f32 = 8.0;

/// A call's detail in weft's code block, a long one held to whole lines until asked for.
fn detail(app: &App, key: String, label: &str, words: &str, k: &Tokens) -> V {
    let words = bounded(words);
    let long = words.lines().count() > HELD_LINES;
    let whole = app.unfolded.contains(&key);
    controls::kit_cx_on(k.scheme, k.bg_soft, |cx| {
        let mut block = weft_kit::CodeBlock::new(key.clone(), "", words).label(label);
        if long {
            block = block
                .max_height(CODE_PAD + HELD_LINES as f32 * CODE_LINE)
                .expandable(
                    whole,
                    "Show all",
                    "Show less",
                    move |app: &mut App, _, all| {
                        if all {
                            app.unfolded.insert(key.clone());
                        } else {
                            app.unfolded.remove(&key);
                        }
                    },
                );
        }
        block.build(cx)
    })
    // The frame is the call's, round all that is said of it.
    .border(0.0, Color::TRANSPARENT)
    .radius(0.0)
}

/// A state's small mark.
fn dot(color: Color) -> V {
    el().size(6.0, 6.0).shrink(0.0).radius(3.0).fill(color)
}

/// How far the arrow of a fold's head is drawn from the head's start: its padding, and the room in
/// the arrow's own square.
pub(crate) const FOLD_IN: f32 = SPACE_1 + SIZE_SMALL * 9.0 / 24.0;

/// The head of a fold, as weft's disclosure row draws one: the chevron, a glyph where it says
/// something, and the words. [`controls::fold`] makes it the control, with its keys and its states.
pub(crate) fn fold_head(mark: Option<V>, words: &str, open: bool, k: &Tokens) -> V {
    row()
        .gap(SPACE_2)
        .pad_xy(SPACE_1, SPACE_0)
        .min_h(CONTROL_H)
        .radius(RADIUS_M)
        .align(Align::Center)
        .hover_fill(k.bg_hover)
        .cursor(Cursor::Pointer)
        .focus_ring(k.accent)
        .child(controls::chevron(open, k.fg_muted))
        .children(mark)
        .child(
            text(words)
                .max_lines(1)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg_muted)
                .shrink(1.0)
                .min_w(0.0),
        )
        // However long the words are, the row ends where its column does.
        .min_w(0.0)
}

/// Whether the turn that the item at `at` is part of still runs: the bot works, the turn did not
/// end, and no later message of the person's began another.
fn turn_runs(app: &App, at: usize) -> bool {
    app.working()
        && !app.shown[at + 1..]
            .iter()
            .any(|s| matches!(s, Shown::Item(Item::User(_) | Item::Ended { .. })))
        && app.shown[..at]
            .iter()
            .rev()
            .find_map(|s| match s {
                Shown::Item(Item::User(said)) => Some(said.took.is_none()),
                _ => None,
            })
            .unwrap_or(true)
}

/// What was done between two replies, on one row: what and on what, how long the turn took, how
/// it went, and the way to the changed files. It opens to a card with a row for each call and
/// thought.
fn run(
    app: &App,
    cx: &Cx,
    (at, id, parts): (usize, i64, &[Part]),
    took: Option<String>,
    live: bool,
    k: &Tokens,
) -> V {
    let turn_id = chat::turn_nonce_at(&app.shown, at);
    let room = column_room(app, cx);
    // A call with no result still runs while its turn does, wherever its run now stands.
    let going = live
        || (parts
            .iter()
            .any(|p| matches!(p, Part::Tool(c) if c.output.is_none()))
            && turn_runs(app, at));
    let asked = going && !app.state.questions.is_empty();
    let described = chat::describe(parts, going, asked);
    let open = app.runs.get(&id).copied().unwrap_or(live);
    let one = call_words::one_call(parts, going, asked);
    let alone = one.is_some();
    let words = one.unwrap_or_else(|| run_words(&described));
    // One sign says it failed or waits, in that colour, beside the words.
    let mark = if described.failed > 0 {
        sign(Glyph::CircleAlert, 14.0, k.danger)
    } else if described.waiting > 0 {
        sign(Glyph::CircleAlert, 14.0, k.warn)
    } else {
        weft::icon(weft::Builtin::Wrench)
            .size(14.0)
            .color(k.fg_muted)
            .el()
    };
    let mut head = fold_head(Some(mark), &words, open, k)
        .label(words.clone())
        // Its words are cut where the column ends, so that the sign after them stays in sight.
        .max_w(room)
        .align_self(Align::Start);
    if let Some(took) = took {
        head = head.child(
            text(took)
                .shrink(0.0)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
        );
    }
    // A tick only when everything came back well.
    let clean = described.failed + described.waiting + described.unfinished == 0;
    head = head.children(if described.running {
        Some(dot(k.lit))
    } else {
        clean.then(|| sign(Glyph::CircleCheck, 12.0, k.fg_muted))
    });
    // No box of its own: each thing in it has one.
    let body = || {
        col()
            .shrink(0.0)
            .pad_edges(Edges {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: SPACE_4 + FOLD_IN,
            })
            .children(
                parts
                    .iter()
                    .map(|part| part_row(app, cx, part, alone, going, room - SPACE_4, k)),
            )
    };
    let fold = controls::fold(
        format!("run-{id}"),
        head,
        open,
        move |app: &mut App, to| {
            app.runs.insert(id, to);
            crate::call_pictures::ask_shown(app);
        },
        body,
    );
    // The arrow stands where the words of an answer start, and the fill under a pointer goes out
    // past it.
    let fold = fold.margin_start(-FOLD_IN);
    let chips = crate::turn_files::listed_from(app, at);
    let changed = changes::changed(app, id, turn_id, parts, chips, open, k);
    if open {
        return col().child(fold).children(changed);
    }
    // Shut, its pictures and the changes are at the end of the row; open, the pictures are with
    // their calls and the changes under the card.
    let pictures = crate::call_pictures::of_run(app, cx, id, parts, k);
    if pictures.is_none() && changed.is_none() {
        return col().child(fold);
    }
    wrap_row()
        .gap(SPACE_2)
        // On the line of the words, also while what was open under them folds away.
        .align(Align::Start)
        .child(fold)
        .children(pictures)
        .children(changed.map(|c| c.margin_xy(0.0, (CONTROL_H - CONTROL_H_SMALL) / 2.0)))
}

/// A run that is counted, the calls that did not come back first, where no cut can hide them.
fn run_words(run: &chat::Described) -> String {
    let apart = [
        (run.failed, "failed"),
        (run.waiting, "waiting for you"),
        (run.unfinished, "not finished"),
    ];
    let mut states: Vec<String> = Vec::new();
    for (n, state) in apart {
        if n == 0 {
            continue;
        }
        // With nothing done to count, the first state says what is counted.
        states.push(if run.text.is_empty() && states.is_empty() {
            format!("{n} {} {state}", if n == 1 { "call" } else { "calls" })
        } else {
            format!("{n} {state}")
        });
    }
    let mut done = run.text.clone();
    if !states.is_empty() && !done.is_empty() {
        // Every verb is ASCII.
        if let Some(first) = done.get_mut(..1) {
            first.make_ascii_lowercase();
        }
        states.push(done);
    } else if states.is_empty() {
        states.push(done);
    }
    call_words::shut(&states.join(", "))
}

/// `alone`: it is the run's only call, so its arguments and output show with the run.
fn part_row(app: &App, cx: &Cx, part: &Part, alone: bool, live: bool, room: f32, k: &Tokens) -> V {
    match part {
        Part::Thinking { id, text: words } => {
            let (id, open) = (*id, app.calls.get(id).copied().unwrap_or(true));
            controls::fold(
                format!("thought-{id}"),
                fold_head(None, "Thought", open, k).max_w(room),
                open,
                move |app: &mut App, to| {
                    app.calls.insert(id, to);
                },
                || {
                    text(bounded(words))
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .color(k.fg_muted)
                        .selectable()
                        .pad_edges(FOLDED)
                },
            )
        }
        Part::Tool(call) => call_row(app, cx, call, alone, live, room, k),
    }
}

/// The room round what a fold of a run opens: it starts where the words of the fold's head do.
const FOLDED: Edges = Edges {
    top: 0.0,
    right: SPACE_2,
    bottom: SPACE_2,
    left: SPACE_1 + SIZE_SMALL + SPACE_2,
};

pub(crate) fn call_row(
    app: &App,
    cx: &Cx,
    call: &Call,
    alone: bool,
    live: bool,
    room: f32,
    k: &Tokens,
) -> V {
    let id = call.id;
    let open = app.calls.get(&id).copied().unwrap_or(alone);
    let asked = live && !app.state.questions.is_empty();
    let state = call_words::state(call, live, asked);
    let name = call_words::line(call, state);
    // A mark only where there is something to see to, after the words, so that all start on one
    // line: a row that went well is its words.
    let mark = match state {
        call_words::State::Failed => Some(sign(Glyph::CircleAlert, 14.0, k.danger)),
        call_words::State::Waiting => Some(sign(Glyph::CircleAlert, 14.0, k.warn)),
        call_words::State::Going => Some(dot(k.lit)),
        _ => None,
    };
    let head = fold_head(None, &name, open, k)
        .label(name.clone())
        .max_w(room)
        .children(mark);
    let shown = || {
        let given = chat::given(&call.args);
        let output = call.output.as_deref();
        // What the row's own words say is not said again over its output.
        let given = (output.is_none() || given.trim() != name)
            .then(|| detail(app, format!("call-{id}:given"), "Arguments", &given, k));
        // One frame for both: each has its own name over it.
        let block = col()
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .clip()
            .children(given)
            .children(output.map(|o| detail(app, format!("call-{id}:output"), "Output", o, k)));
        col()
            .gap(SPACE_1)
            .pad_edges(FOLDED)
            .child(block)
            .children(crate::call_pictures::shown(
                app,
                cx,
                call,
                room - FOLDED.left - FOLDED.right,
                k,
            ))
    };
    let out = controls::fold(
        format!("call-{id}"),
        head,
        open,
        move |app: &mut App, to| {
            app.calls.insert(id, to);
            crate::call_pictures::ask_shown(app);
        },
        shown,
    );
    // The pictures of a shut call and Undo are at the end of its first line, and wrap under it when
    // the line is narrow.
    let pictures = (!open)
        .then(|| crate::call_pictures::of_call(app, cx, call, k))
        .flatten();
    let undo = changes::undo(app, call, k);
    if pictures.is_none() && undo.is_none() {
        return out;
    }
    wrap_row()
        .gap(SPACE_2)
        .align(Align::Start)
        .child(out.w(POPOVER_W / 3.0).grow(1.0))
        .children(pictures)
        .children(undo.map(|u| row().align(Align::Center).min_h(CONTROL_H).child(u)))
}

/// What is not a reply, a run, a plan or the person's: one quiet line, or a card.
fn line(cx: &Cx, app: &App, item: &Item, latest: bool, k: &Tokens) -> V {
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
    // A turn that stopped: what stopped it, and Continue if it can go on.
    let stopped = |words: String, interrupted: Option<Interrupted>| {
        let offered = latest
            && interrupted.as_ref().is_none_or(Interrupted::goes_on)
            && !app.last_only_read();
        let end = item.id();
        let go_on = offered.then(|| {
            controls::small(k, "continue-turn".to_owned(), "Continue", "Continue", busy)
                .on_press(move |app: &mut App| app.proceed(end, interrupted.as_ref()))
        });
        row()
            .gap(SPACE_2)
            .align(Align::Center)
            .child(quiet(words))
            .children(go_on)
    };
    match item {
        Item::Ended {
            interrupted: Some(turn),
            ..
        } => stopped("This was interrupted.".to_owned(), Some(turn.clone())),
        Item::Ended {
            reason,
            error,
            plan_limit,
            ..
        } => match reason.as_str() {
            "limit" => {
                let why = error.as_deref().unwrap_or("it reached its step limit");
                stopped(format!("The turn stopped: {why}."), None)
            }
            _ => {
                let aborted = reason == "aborted";
                let (sign_ink, ink, words) = if aborted {
                    (k.fg_muted, k.fg_muted, "Stopped.".to_owned())
                } else {
                    let why = error.as_deref().unwrap_or(reason);
                    (k.danger, k.fg, format!("The reply failed: {why}"))
                };
                // The newest turn's failure is shown by a bot that has a mascot.
                let face = app.bot().filter(|_| latest && !aborted).and_then(|bot| {
                    let alive = Alive {
                        state: MascotState::Error,
                                        reduced: cx.reduced_motion(),
follows: true,
                    };
                    mascot_tile(bot, avatars::MASCOT_SIDE, k, alive)
                });
                let mut r = row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(face.unwrap_or_else(|| sign(Glyph::CircleAlert, 14.0, sign_ink)))
                    // As wide as its words, and no wider than a line is read at, so that
                    // Retry is beside them.
                    .child(
                        quiet(words)
                            .color(ink)
                            .max_w(THREAD_W * 2.0 / 3.0)
                            .shrink(1.0)
                            .min_w(0.0),
                    );
                if let Some(b) = retry() {
                    r = r.child(b);
                }
                if latest && let Some(limit) = plan_limit {
                    r = r.children(later::go_on(app, cx, k, limit, busy));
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
        Item::Sources { id, sources } => crate::sources::fold(app, *id, sources, k),
        Item::Steered { text, .. } => quiet(format!("You steered: {text}")),
        Item::Forked { .. } => quiet(
            "Forked here. The bot goes on from before the greyed messages above; they are kept to read."
                .to_owned(),
        ),
        Item::RewindLesson { lesson, .. } => col()
            .key("rewind-lesson")
            .gap(SPACE_0)
            .pad_xy(SPACE_3, SPACE_2)
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .child(
                text("Lesson kept from rewound branch")
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .weight(WEIGHT_STRONG)
                    .color(k.fg_muted),
            )
            .child(
                text(lesson.clone())
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg),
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
        Item::Notice { text, .. } => quiet(text.clone()),
        Item::Fallback {
            from, to, error, ..
        } => quiet(format!(
            "Switched to fallback model {to} ({from} failed: {error})."
        )),
        Item::RoutineCard {
            card,
            proposal,
            when,
            status,
            ..
        } => match app.state.open.as_ref() {
            Some(open) => {
                crate::routine_card::view(app, k, &open.bot, card, proposal, when, *status)
            }
            None => col(),
        },
        Item::BriefCard {
            brief_id,
            title,
            summary,
            actions,
            ..
        } => {
            let mut card = col()
                .gap(SPACE_2)
                .pad(SPACE_4)
                .radius(RADIUS_L)
                .fill(k.bg_card)
                .child(
                    text(title.clone())
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .color(k.fg),
                )
                .child(
                    text(summary.clone())
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .color(k.fg_muted),
                );
            if let Some(bot) = app.state.open.as_ref().map(|o| o.bot.as_str()) {
                for act in actions {
                    let on = brief::On {
                        place: "brief",
                        bot,
                        card: brief_id,
                    };
                    card = card.child(brief::action(cx, app, k, on, act, true));
                }
            }
            card
        }
        // Replies, calls, thinking and the person's own are drawn by their own parts.
        Item::User(_) | Item::Reply { .. } | Item::Thinking { .. } | Item::Tool(_) => quiet(String::new()),
    }
}

// ---- The message box ----

/// What a person is told before attaching or dropping a file: what a bot can read of it.
const ATTACH_TIP: &str =
    "Attach text, code, PDF, Office files or pictures, up to 25 MiB each, or teach a task";
const ADD_MENU: &str = "composer:add";
/// The list of windows a picture can be taken of, and where the service's answer is kept.
const PICTURE_MENU: &str = "composer:picture";
const WINDOWS: &str = "composer:windows";
/// The most windows the list offers, and the most characters it shows of one.
const MOST_WINDOWS: usize = 12;
const WINDOW_NAME: usize = 48;
const ATTACH_KINDS: &str = "Attach files, up to 25 MiB each, a recording up to 200. Bots read text and code, PDF, .docx, .xlsx, .pptx, PNG, JPEG, GIF or WebP pictures up to 5 MiB, and the words of .m4a, .mp3, .wav and .mp4.";

/// The box a message is written in, in a chat, a Room and Quick Ask: a fill with a round corner,
/// what goes with the message (`top`), the words, and one row of round buttons under them. The
/// words, the pills and the first button's sign start on one edge.
pub(crate) fn message_box(k: &Tokens, top: Option<V>, words: V, tools: Vec<V>) -> V {
    col()
        // One inset all round, and the corner of a round button with that room round it.
        .pad(SPACE_2)
        .fill(k.bg_soft)
        .radius(RADIUS_BOX)
        // Its place is there with nothing in it, so that the words keep theirs, and the focus.
        .child(
            col()
                .key("box-top")
                .shrink(0.0)
                .ease_height(controls::unfold())
                .children(top),
        )
        .child(words)
        .child(
            row()
                .shrink(0.0)
                .gap(SPACE_1)
                .align(Align::Center)
                .children(tools),
        )
}

/// A list called up by what is typed in the message box `boxed`, over that box. It takes no focus:
/// the words go on being typed, and the box's own keys choose a line. A press anywhere else puts it
/// away.
pub(crate) fn over_box(
    k: &Tokens,
    boxed: &str,
    key: &str,
    label: &str,
    dismiss: impl Fn(&mut App) + 'static,
    list: V,
) -> V {
    overlay()
        .key(key.to_owned())
        .role(Role::ListBox)
        .label(label)
        .enter(controls::arrive())
        .exit(controls::arrive())
        .no_focus()
        .anchor(boxed.to_owned())
        .placement(
            Placement::default()
                .side(Side::Top)
                .cross(Cross::Start)
                .gap(SPACE_2),
        )
        .on_dismiss(dismiss)
        .child(
            list.w(POPOVER_W)
                .pad(SPACE_2)
                .fill(k.bg_raised)
                .radius(RADIUS_BUBBLE)
                .shadows(edge(k.scheme)),
        )
}

/// The room round the words of a message box: with the box's own inset they start where the sign
/// in the first button does.
pub(crate) const BOX_WORDS: (f32, f32) = ((FIELD_H - ICON) / 2.0, SPACE_2);

/// The mode the next message is sent in, said while it is on: pressed, it is off again.
fn plan_chip(app: &App, k: &Tokens) -> Option<V> {
    app.plan_mode.then(|| {
        controls::button(
            k,
            "plan-mode-toggle".to_owned(),
            "Plan mode on: read-only planning turn",
            false,
        )
        .role(Role::Checkbox)
        .checked(true)
        .h(FIELD_H)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_1)
        .radius(RADIUS_PILL)
        .fill(k.tile_fill())
        .hover_fill(k.tile_fill_hover())
        .tip("Plan mode on: read-only planning turn. Click to return to normal mode.")
        .on_press(|app: &mut App| app.toggle_plan_mode())
        .child(sign(Glyph::ListChecks, ICON, k.fg))
        .child(controls::words("Plan", SIZE_SMALL, LEADING_SMALL, k.fg).weight(500))
        .child(sign(Glyph::X, SIZE_SMALL, k.fg_muted))
    })
}

/// Talk back and forth, said while it is on: pressed, it is off again.
fn talk_chip(app: &App, k: &Tokens) -> Option<V> {
    crate::talk_back::on(app).then(|| {
        controls::button(
            k,
            crate::talk_back::SWITCH.to_owned(),
            "Talking back and forth",
            false,
        )
        .role(Role::Checkbox)
        .checked(true)
        .h(FIELD_H)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_1)
        .radius(RADIUS_PILL)
        .fill(k.tile_fill())
        .hover_fill(k.tile_fill_hover())
        .tip("Talking back and forth: what you say is sent, and the reply is read aloud. Click or press Esc to stop.")
        .on_press(crate::talk_back::off)
        .child(sign(Glyph::Speaker, ICON, k.fg))
        .child(controls::words("Talk", SIZE_SMALL, LEADING_SMALL, k.fg).weight(500))
        .child(sign(Glyph::X, SIZE_SMALL, k.fg_muted))
    })
}

/// `.composer`: the message box at the log's foot.
fn composer(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let working = app.working();
    let agent = bot.agent.as_ref().is_some_and(|a| !a.is_empty());
    let placeholder = if app.dropping {
        "Drop the files here to attach them".to_owned()
    } else if bot.paused {
        "Resume the bot to send a message".to_owned()
    } else if !app.state.questions.is_empty() && !agent {
        "Or say what to do instead: that denies the request".to_owned()
    } else if crate::talk_back::speaks(app) {
        "Speaking… Press the microphone to speak yourself".to_owned()
    } else if crate::talk_back::on(app) && app.voice_active() {
        "Speak: it is sent when you pause".to_owned()
    } else if crate::talk_back::on(app) && !working {
        "Press the microphone to speak, or type".to_owned()
    } else if working && agent {
        "Enter queues it for later".to_owned()
    } else if working {
        "Enter queues, ⌥Enter steers the turn".to_owned()
    } else {
        format!("Message {}", bot.name)
    };
    let words = text_area(COMPOSER)
        .value(&app.text)
        .placeholder(&placeholder)
        .on_change(|app: &mut App, act, new| {
            crate::at_files::typed(app, act, new);
            app.type_composer(new);
            crate::slash::changed(app);
        })
        .on_key_with(|app: &mut App, act, ev| app.composer_key(act, ev))
        .on_paste(|app: &mut App, _, item| {
            if !item.files.is_empty() {
                app.attach(item.files);
            }
        })
        .on_submit(|app: &mut App, act| {
            if app.submit(false) {
                talk::to_end(app, act);
            }
        })
        .submit_on_enter(true)
        .min_rows(if starters::fresh(app) { 2 } else { 1 })
        .max_rows(8)
        .pad_xy(BOX_WORDS.0, BOX_WORDS.1)
        .font_size(text_size::of(SIZE_CHAT))
        .line_height(text_size::of(LEADING_CHAT))
        .color(k.fg)
        .focus_ring(Color::TRANSPARENT);
    let ready = !app.message().is_empty()
        && !bot.paused
        && !app.state.uploading()
        && !app.state.changing()
        && !crate::first_run::signs_in(app, bot);
    let (queue_send, button) = if working {
        // Esc denies the question that waits first, so it stops the bot only with none.
        let tip = if app.state.questions.is_empty() {
            "Stop the bot (Esc)"
        } else {
            "Stop the bot"
        };
        let queue_send = ready.then(|| {
            // An installed agent's question stays: what is sent only waits its turn.
            let denies = !app.state.questions.is_empty() && !agent;
            let (label, tip) = if denies {
                ("Send instead", "Send instead (Enter)")
            } else {
                ("Queue message", "Queue message (Enter)")
            };
            controls::icon_of(k, SEND, label, Glyph::ArrowUp, Kind::Primary, false, false)
                .radius(RADIUS_PILL)
                .tip(tip)
                .on_press_with(|app: &mut App, act| {
                    if app.submit(false) {
                        talk::to_end(app, act);
                    }
                })
        });
        // The stop is never the lit one: it is there for when the person wants it.
        let stop = controls::icon_of(
            k,
            STOP,
            "Stop the bot",
            Glyph::Stop,
            Kind::Fill,
            false,
            false,
        )
        .radius(RADIUS_PILL)
        .fill(k.tile_fill())
        .hover_fill(k.tile_fill_hover())
        .tip(tip)
        .on_press(|app: &mut App| app.stop());
        (queue_send, stop)
    } else {
        let send = controls::icon_of(
            k,
            SEND,
            "Send",
            Glyph::ArrowUp,
            Kind::Primary,
            false,
            !ready,
        )
        .radius(RADIUS_PILL)
        .tip("Send (Enter)")
        .on_press_with(|app: &mut App, act| {
            if app.submit(false) {
                talk::to_end(app, act);
            }
        });
        (None, send)
    };
    let (attach, add_list) = add_menu(app, cx, k, bot);
    let tip_hold;
    let (dictate_label, dictate_tip, dictate_kind) = match app.voice_state() {
        VoiceState::Listening => (
            "Stop listening",
            "Stop listening and transcribe (Esc to cancel)",
            Kind::Danger,
        ),
        VoiceState::Transcribing => (
            "Cancel transcription",
            "Transcribing… Click or press Esc to cancel",
            Kind::Fill,
        ),
        VoiceState::Idle | VoiceState::Error(_) => (
            "Dictate",
            if let (true, Some(chord)) = (app.has_voice_backend(), app.shell.talk.held()) {
                tip_hold =
                    format!("Hold {chord} to talk, or click to start and click again to stop");
                tip_hold.as_str()
            } else if app.has_voice_backend() {
                "Dictate with speech recognition on this Mac (click to start, click again to stop)"
            } else {
                "Dictate with the system's Dictation (on this Mac)"
            },
            Kind::Ghost,
        ),
    };
    let dictate = controls::icon_of(
        k,
        crate::shell::DICTATE,
        dictate_label,
        Glyph::Mic,
        dictate_kind,
        false,
        false,
    )
    .radius(RADIUS_PILL)
    .tip(dictate_tip)
    .on_press_with(|app: &mut App, act| {
        app.toggle_voice_ptt(act);
    });
    let voice_status = voice_status_badge(app, cx, k);
    // What is heard while the person speaks, dimmed: it is not the message until it is text.
    let heard = (!app.voice_partial().is_empty()).then(|| {
        {
            let (size, line) = (text_size::of(SIZE_CHAT), text_size::of(LEADING_CHAT));
            controls::words(app.voice_partial(), size, line, k.fg_muted)
        }
        .key(voice::VOICE_PARTIAL)
        // Under what is typed, whose caret has a room of its own before it.
        .pad_edges(Edges {
            top: 0.0,
            right: BOX_WORDS.0 + settings::CARET_ROOM,
            bottom: BOX_WORDS.1,
            left: BOX_WORDS.0 + settings::CARET_ROOM,
        })
    });
    // With no way to reach a model there is the sign-in instead of the model.
    let model = (!crate::first_run::signs_in(app, bot))
        .then(|| lists::model_chip(app, k).on_press(|app: &mut App| app.toggle(Popover::Model)))
        .map(|chip| chip.radius(RADIUS_PILL));
    let context_ctl = talk::meter(app, cx, k).or_else(|| talk::context_button(app, k));
    let mut tools = vec![attach];
    tools.extend(add_list);
    tools.extend(plan_chip(app, k).filter(|_| !agent));
    tools.extend(talk_chip(app, k));
    tools.push(
        row()
            .grow(1.0)
            .justify(weft::Justify::Center)
            .children(talk::jump_button(app, k)),
    );
    tools.extend(voice_status);
    tools.extend(context_ctl);
    tools.extend(model);
    tools.push(dictate);
    tools.extend(queue_send);
    tools.push(button);
    let words = col().child(words).children(heard);
    let boxed = message_box(k, lists::attached(app, k), words, tools)
        .key(BOX)
        .shadows(if app.dropping {
            shadow_dropping(k.accent)
        } else {
            Vec::new()
        });
    col()
        .shrink(0.0)
        .child(el().h(SPACE_2).shrink(0.0))
        .child(foot(boxed, !starters::fresh(app)))
        .children(crate::slash::view(app, k))
        .children(crate::at_files::view(app, k))
}

/// The `+` of the message box: attach files or a picture of a window, teach the bot a task in its
/// browser, plan first, or ask aside.
/// The button, and the list it opens.
fn add_menu(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> (V, Option<V>) {
    let shown = app.forms.is_open(ADD_MENU);
    let label =
        "Attach files or a picture, teach a task, plan first, talk back and forth or ask aside";
    let mut button = controls::icon(k, ATTACH, label, Glyph::Plus, false, false)
        .radius(RADIUS_PILL)
        .tip(ATTACH_TIP)
        .on_press(|app: &mut App| app.forms.toggle(ADD_MENU));
    if shown {
        button = button.expanded(true);
    }
    let list = shown.then(|| {
        let id = bot.id.clone();
        let off = teach_refused(app, bot);
        let teach = match off {
            Some(why) => format!("Teach {} a task… ({why})", bot.name),
            None => format!("Teach {} a task…", bot.name),
        };
        let meeting = crate::meeting::refused(app);
        let mut items = vec![
            weft::MenuItem::new("Attach files…")
                .on_press_with(|app: &mut App, act| app.choose_files(act)),
            weft::MenuItem::new("Attach a picture of a window…").on_press(ask_windows),
            weft::MenuItem::new("Notes from a recording…")
                .on_press_with(|app: &mut App, act| app.choose_recording(act)),
            weft::MenuItem::new(match meeting {
                Some(why) => format!("Record a meeting… ({why})"),
                None => "Record a meeting…".to_owned(),
            })
            .disabled(meeting.is_some())
            .on_press(crate::meeting::ask),
            weft::MenuItem::new(teach)
                .disabled(off.is_some())
                .on_press(move |app: &mut App| crate::skills::teach(app, &id)),
        ];
        if bot.agent.as_ref().is_none_or(Vec::is_empty) {
            let refused = talk::aside_refused(app);
            items.push(
                weft::MenuItem::new(match refused {
                    Some(why) => format!("Make a skill from this chat… ({why})"),
                    None => "Make a skill from this chat…".to_owned(),
                })
                .disabled(refused.is_some())
                .on_press(crate::skill_draft::begin),
            );
        }
        // An agent run by itself has its own way to plan.
        if bot.agent.as_ref().is_none_or(Vec::is_empty) {
            items.push(
                weft::MenuItem::new("Plan first, change nothing")
                    .checked(app.plan_mode)
                    .on_press(|app: &mut App| app.toggle_plan_mode()),
            );
        }
        let refused = crate::talk_back::refused(app);
        items.push(
            weft::MenuItem::new(match refused {
                Some(why) => format!("Talk back and forth ({why})"),
                None => "Talk back and forth".to_owned(),
            })
            .checked(crate::talk_back::on(app))
            .disabled(refused.is_some())
            .on_press_with(crate::talk_back::toggle),
        );
        let refused = talk::aside_refused(app);
        items.push(
            weft::MenuItem::new(match refused {
                Some(why) => format!("Ask aside… ({why})"),
                None => "Ask aside…".to_owned(),
            })
            .disabled(refused.is_some())
            .on_press_with(|app: &mut App, act| {
                talk::open_aside(app, act);
            }),
        );
        weft::menu(cx, "add-menu", ATTACH, items, |app: &mut App| {
            app.forms.set_open(ADD_MENU, false)
        })
    });
    let list = list.or_else(|| (app.forms.is_open(PICTURE_MENU)).then(|| picture_menu(app, cx)));
    (button, list)
}

/// Why `bot` cannot be taught a task now: a recording takes the person's clicks in the browser a
/// turn would be driving.
pub(crate) fn teach_refused(app: &App, bot: &Bot) -> Option<&'static str> {
    if bot.recording {
        Some("already recording")
    } else if app.working() || bot.busy {
        Some("after this reply")
    } else {
        None
    }
}

/// The list of what a picture can be taken of opens, and the windows are asked for.
pub(crate) fn ask_windows(app: &mut App) {
    app.forms.set_open(PICTURE_MENU, true);
    app.read_now(WINDOWS, "list_windows", serde_json::json!({}));
}

/// What a picture can be taken of: the screen, and the windows of other apps as they are now.
fn picture_menu(app: &App, cx: &Cx) -> V {
    let take = |label: String, window: Option<i64>| {
        let name = format!("Picture of {label}");
        weft::MenuItem::new(match window {
            Some(_) => label,
            None => "The whole screen".to_owned(),
        })
        .on_press_with(move |app: &mut App, act| {
            let lines = app.state.take_picture(window, &name);
            app.send_all(lines);
            act.focus(COMPOSER);
        })
    };
    let mut items = vec![
        take("the screen".to_owned(), None),
        weft::MenuItem::separator(),
    ];
    let pages = &app.state.pages;
    if let Some(found) = pages.get(WINDOWS) {
        let windows: Vec<crate::quick_ask::Win> =
            serde_json::from_value(found["windows"].clone()).unwrap_or_default();
        items.extend(windows.iter().take(MOST_WINDOWS).map(|w| {
            let said = if w.title.is_empty() {
                w.app.clone()
            } else {
                format!("{}: {}", w.app, w.title)
            };
            let cut = said.chars().count() > WINDOW_NAME;
            let head: String = said.chars().take(WINDOW_NAME).collect();
            take(format!("{head}{}", if cut { "…" } else { "" }), Some(w.id))
        }));
        if windows.is_empty() {
            items.push(weft::MenuItem::new("No window of another app is open").disabled(true));
        }
    } else if pages.error(WINDOWS).is_some() {
        items.push(weft::MenuItem::new("The windows could not be listed").disabled(true));
    } else {
        items.push(weft::MenuItem::new("Looking for windows…").disabled(true));
    }
    weft::menu(cx, "picture-menu", ATTACH, items, |app: &mut App| {
        app.forms.set_open(PICTURE_MENU, false)
    })
}

/// Compact inline pill next to the microphone button while click-to-dictate is active.
fn voice_status_badge(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    match app.voice_state() {
        VoiceState::Listening => {
            Some(
                row()
                    .key(voice::VOICE_STATUS)
                    .role(Role::Status)
                    .gap(SPACE_1)
                    .align(Align::Center)
                    .h(CONTROL_H_SMALL)
                    .pad_xy(SPACE_2, 0.0)
                    .radius(RADIUS_PILL)
                    .fill(k.warn_soft)
                    .child(controls::beat(
                        cx,
                        el().size(6.0, 6.0).radius(RADIUS_PILL).fill(k.warn),
                        0,
                    ))
                    .child(
                        text(app.shell.talk.held().map_or_else(
                            || "Listening…".to_owned(),
                            |c| format!("Listening · {c}"),
                        ))
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .weight(500)
                        .color(k.warn),
                    ),
            )
        }
        VoiceState::Transcribing => Some(
            row()
                .key(voice::VOICE_STATUS)
                .role(Role::Status)
                .align(Align::Center)
                .h(CONTROL_H_SMALL)
                .pad_xy(SPACE_2, 0.0)
                .radius(RADIUS_PILL)
                .fill(k.bg_soft_2)
                .child(
                    text("Transcribing…")
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .weight(500)
                        .color(k.fg_muted),
                ),
        ),
        VoiceState::Idle | VoiceState::Error(_) => None,
    }
}

/// Inline dismissible alert above the composer when click-to-dictate capture or permission fails.
fn voice_error_notice(app: &App, k: &Tokens) -> Option<V> {
    let why = match app.voice_state() {
        VoiceState::Error(msg) => msg.as_str(),
        _ => return None,
    };
    Some(
        row()
            .key(voice::VOICE_ERROR)
            .role(Role::Alert)
            .gap(SPACE_2)
            .align(Align::Center)
            .pad_xy(0.0, SPACE_1)
            .child(controls::words(why, SIZE_UI, LEADING, k.danger).grow(1.0))
            .child(
                controls::small(
                    k,
                    voice::VOICE_ERROR_DISMISS.to_owned(),
                    "Dismiss",
                    "Dismiss",
                    false,
                )
                .on_press(|app: &mut App| app.dismiss_voice_error()),
            ),
    )
}
