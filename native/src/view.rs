//! The window as elements: a function from [`App`] to a tree, styled by the tokens of
//! `docs/design-system.md` (`tokens`). The page it replaces is `window/ui`; each part below says
//! which of its components it is.

use crate::activity;
use crate::addons;
use crate::app::{
    ATTACH, App, BOX, COMPOSER, LOG, Popover, SEND, SHOWN_CHARS, STOP, Screen, open_link,
};
use crate::ask;
use crate::attention;
use crate::bot_settings;
use crate::brief;
use crate::call_words;
use crate::changes;
use crate::chat::{self, Call, Item, Part, Said, Shown, Status};
use crate::controls::Kind;
use crate::controls::{self, Tip};
use crate::conversations;
use crate::icons::{Glyph, sign, sign_icon};
use crate::later;
use crate::lists;
use crate::live_strip;
use crate::nav::{self, RowState};
use crate::pages;
use crate::pointed;
use crate::settings;
use crate::starters;
use crate::state::Bot;
use crate::talk;
use crate::times;
use crate::today;
use crate::tokens::*;
use crate::voice::{self, VoiceState};
use weft::motion::Motion;
use weft::{
    Align, Color, ColorExt, Cursor, Cx, Edges, El, Justify, Placement, Rect, Reorder, Role, Side,
    col, el, list, row, text, text_area, wrap_row,
};
use weft_kit::Tone as KitTone;
use weft_md::{CodeHeader, MdStyle, Quote, TableRules};

type V = El<App>;

/// How a reply's Markdown is set, as weft draws it: a quote with a bar at its start, code in a
/// bordered block under a strip with its language and its Copy, a table ruled by its rows.
pub const MARKDOWN: MdStyle = MdStyle {
    quote: Quote::Bar,
    code_border: true,
    code_header: CodeHeader::Always,
    table_rules: TableRules::Grid,
};

/// The window is too narrow for the sidebar beside the page.
pub(crate) fn narrow(cx: &Cx) -> bool {
    cx.size().0 < DRAWER_W
}

/// The width the sidebar takes beside the page.
pub(crate) fn side_taken(cx: &Cx) -> f32 {
    if narrow(cx) { 0.0 } else { RAIL_W + SIDE_W }
}

/// The room a page has beside the sidebar and the panes.
pub(crate) fn page_room(app: &App, cx: &Cx) -> f32 {
    cx.size().0 - side_taken(cx) - changes::taken(app, cx) - crate::pane::taken(app, cx)
}

/// The room the conversation's column has (the
/// column is `w_full().max_w(THREAD_W)`, so it is the room up to `THREAD_W`).
fn column_room(app: &App, cx: &Cx) -> f32 {
    (page_room(app, cx) - 2.0 * SPACE_5).clamp(0.0, THREAD_W)
}

pub fn view(app: &App, cx: &Cx) -> V {
    let k = Tokens::of(cx.scheme());
    let mut main = row().grow(1.0).w(0.0).child(sheet(app, cx, &k));
    if let Some(pane) = changes::pane(app, cx, &k) {
        main = main.child(pane);
    }
    if let Some(pane) = crate::pane::pane(app, cx, &k) {
        main = main.child(pane);
    }
    // A day turns over without the service saying anything: every window looks each minute.
    let mut window = row().on_interval(60.0, App::tick).fill(k.bg);
    if !narrow(cx) {
        window = window.child(sidebar(app, cx, &k).w(RAIL_W + SIDE_W).shrink(0.0));
    }
    let mut window = window.child(main);
    if narrow(cx) && app.drawer {
        window = window.children(drawer(app, cx, &k));
    }
    // A pane too wide for the row floats over all of it, with the scrim that closes it.
    for over in changes::overlay(app, cx, &k) {
        window = window.child(over);
    }
    for over in crate::pane::overlay(app, cx, &k) {
        window = window.child(over);
    }
    // The list or menu a chip or a title opened: weft draws it over the rest.
    // The palette is a sheet over all of it.
    window
        .children(crate::rooms::dialog(app, cx, &k))
        .children(lists::open_list(app, cx, &k))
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
        .initial_focus("search")
        .on_dismiss(|app: &mut App| app.drawer = false)
        .on_key(|app: &mut App, ev| ev.key == "Escape" && std::mem::take(&mut app.drawer))
        .h(window_h)
        .child(
            sidebar(app, cx, k)
                .w((window_w - 2.0 * SPACE_6).min(RAIL_W + SIDE_W))
                .h(window_h),
        );
    [scrim, sheet]
}

// ---- The sidebar ----

/// `.avatar`: the bot's sign on a wash of its colour.
pub(crate) fn avatar(bot: &Bot, size: f32, k: &Tokens) -> V {
    let font = if size > AVATAR {
        SIZE_CHAT_HEAD / 1.4
    } else {
        SIZE_SMALL
    };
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
    let face = el()
        .size(size, size)
        .shrink(0.0)
        .radius(RADIUS_M)
        .fill(tint.with_alpha(0.24))
        .center();
    // The icon of that name (`.avatar svg.lucide`: four fifths of the face), else the characters.
    if let Some(sign) = crate::avatars::sign(&bot.avatar, 0.8 * size, true, ink) {
        return face.child(sign);
    }
    face.child(text(mark).font_size(font).weight(WEIGHT_STRONG).color(ink))
}

/// `#rrggbb`, as a bot's colour is saved.
pub(crate) fn parse_color(hex: &str) -> Option<Color> {
    let digits = hex.strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(Color::hex)
}

/// A line of the sidebar: a bot's, or a page's. While the pointer is on another one the fill is
/// there, and the current row is told by its words' weight.
fn side_row(app: &App, k: &Tokens, key: String, name: &str, current: bool) -> V {
    let line = side_line(app, k, key.clone(), name, current);
    pointed::row(app, k, &key, line)
}

/// Whether the row `key` is a page of the rail.
fn on_rail(key: &str) -> bool {
    matches!(key, "today" | "activity" | "addons" | "settings")
}

/// `side_row` that says nothing of the pointer.
fn side_line(app: &App, k: &Tokens, key: String, name: &str, current: bool) -> V {
    // The rail and the list are two lists: a pointer on one takes no fill from the other.
    let filled = current
        && (app.pointed.row()).is_none_or(|row| row == key || on_rail(row) != on_rail(&key));
    row()
        .key(key)
        .role(Role::Button)
        .label(name)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .h(CONTROL_H)
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(if filled {
            k.bg_current
        } else {
            Color::TRANSPARENT
        })
        .pressed_fill(k.bg_current)
        .animate(Motion::ease(FAST))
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

fn name_text(name: &str, current: bool, k: &Tokens) -> V {
    text(name)
        .weight(if current { 500 } else { 400 })
        .max_lines(1)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .w(0.0)
        .grow(1.0)
}

/// `li.bot`: a bot's row, and over its end the `⋯` that opens the menu of the bot. The row opens
/// the bot and leaves in front the page a bot's page was (Routines, Memory, Channels, Settings);
/// it is the `index`th of `order`'s list, so it is dragged up or down among the bots shown with it
/// (a line shows where it lands), and moved by Alt+↑ and Alt+↓ too.
fn bot_row(app: &App, cx: &Cx, k: &Tokens, bot: &Bot, order: &Reorder<App>, index: usize) -> V {
    let current = app.screen.of_bot() && app.state.open.as_ref().is_some_and(|o| o.bot == bot.id);
    let id = bot.id.clone();
    let row_key = format!("bot-{}", bot.id);
    // With its conversations listed under it, the one that is open has the fill: one row of the
    // sidebar has it at a time.
    let listed = app.screen == Screen::Chat
        && !narrow(cx)
        && (app.state.open.as_ref())
            .and_then(|o| o.conversation.as_deref())
            .is_some_and(|open| {
                conversations::recent(&app.state.conversations, LISTED)
                    .iter()
                    .any(|c| c.id == open)
            });
    let mut r = side_row(app, k, row_key.clone(), &bot.name, current && !listed)
        .tip("Alt+↑ and Alt+↓ move it")
        .on_press_with(move |app: &mut App, act| {
            app.open_keeping_page(&id);
            if app.screen == Screen::Chat {
                act.focus(COMPOSER);
            }
        })
        .h(AVATAR_LIST + 2.0 * SPACE_2)
        .child(avatar_sized(bot, AVATAR_LIST, SIZE_HEAD, k));
    // The second line is what there is to know of it now, and with nothing new what it is for.
    let state = nav::row_state(bot, app.state.unread.contains(&bot.id));
    let says = match state {
        RowState::Working => controls::stands(k, "Working…", false),
        RowState::Waiting => controls::stands(k, "Needs you", true),
        RowState::Paused => controls::stands(k, "Paused", false),
        RowState::Unread => controls::stands(k, "New reply", false).color(k.fg),
        RowState::Idle => controls::stands(
            k,
            if bot.about.is_empty() {
                "Ready"
            } else {
                &bot.about
            },
            false,
        ),
    };
    r = r.child(
        col()
            .w(0.0)
            .grow(1.0)
            .child(
                text(&bot.name)
                    .weight(if current || state == RowState::Unread {
                        WEIGHT_STRONG
                    } else {
                        500
                    })
                    .max_lines(1)
                    .font_size(SIZE_UI)
                    .line_height(LEADING_SMALL)
                    .color(k.fg),
            )
            .child(says.line_height(LEADING_SMALL).max_lines(1).shrink(1.0)),
    );
    if let Some(profile) = nav::profile_badge(bot.browser_profile.as_deref()) {
        r = r.child(
            controls::tag(k, &short(&profile), KitTone::Neutral)
                .key(format!("bot-profile-{}", bot.id)),
        );
    }
    if state == RowState::Working {
        r = r.child(controls::beat(
            cx,
            el().key(format!("pulse-{}", bot.id))
                .size(SPACE_2, SPACE_2)
                .shrink(0.0)
                .radius(SPACE_1)
                .fill(k.lit),
            0,
        ));
    }
    let line = col()
        .shrink(0.0)
        .child(order.item(cx, index, row_key.clone(), r))
        .child(more(app, cx, k, bot, &row_key));
    let chosen = app.state.open.as_ref().is_some_and(|o| o.bot == bot.id);
    col()
        .key(format!("li-{}", bot.id))
        .shrink(0.0)
        .gap(SPACE_0)
        .child(line)
        // The drawer keeps to what a window has no other way to: the header of the chat already
        // offers the conversations, and listed here they pushed the other bots out of sight.
        .children((chosen && !narrow(cx)).then(|| talks(app, k)).flatten())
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

/// `li.bot > .more`: the round `⋯` button at the row's end, drawn while the row is pointed at,
/// has the focus, or its menu is open. The menu has the one thing a bot's row can do: pause it, or
/// let it work again.
fn more(app: &App, cx: &Cx, k: &Tokens, bot: &Bot, row_key: &str) -> V {
    let key = format!("bot-more-{}", bot.id);
    let open = app.palette.menu.as_deref() == Some(bot.id.as_str());
    let shown = open || cx.focus_within(row_key);
    let toggle = bot.id.clone();
    let trigger = controls::icon(
        k,
        key.clone(),
        &format!("More actions: {}", bot.name),
        Glyph::Ellipsis,
        true,
        false,
    )
    .fill(k.bg_current)
    .expanded(open)
    .tip("More actions")
    .on_press(move |app: &mut App| {
        app.palette.menu = if app.palette.menu.as_deref() == Some(toggle.as_str()) {
            None
        } else {
            Some(toggle.clone())
        };
    });
    let mut place = row()
        .absolute()
        .top(0.0)
        .bottom(0.0)
        .right(SPACE_1)
        .align(Align::Center)
        .child(trigger);
    if !shown {
        place = place.show_on_hover();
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

/// A section's quiet name, and at its end the round `+` that makes one of what it lists.
fn heading(name: &str, add: V, k: &Tokens) -> V {
    row()
        .h(CONTROL_H)
        .pad_edges(Edges {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: SPACE_2,
        })
        .shrink(0.0)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .child(
            text(name)
                .role(Role::Heading)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg_muted),
        )
        .child(add)
}

/// `button.round.ghost` beside a heading: a `+` that makes what the heading lists.
fn add_button(
    k: &Tokens,
    key: &str,
    label: &str,
    tip: &str,
    press: impl Fn(&mut App, &mut weft::Act) + 'static,
) -> V {
    controls::icon(k, key, label, Glyph::Plus, true, false)
        .tip(tip)
        .on_press_with(press)
}

/// A page of the rail: its sign over its name, in a square that is filled for the page in front.
/// `n` is the night's tokens.
fn rail_tile(
    app: &App,
    n: &Tokens,
    key: &str,
    name: &str,
    glyph: Glyph,
    screen: Screen,
    needs: usize,
) -> V {
    let active = app.screen == screen;
    let ink = if active { n.fg } else { n.fg_muted };
    let says = match needs {
        0 => name.to_owned(),
        1 => format!("{name}, 1 needs you"),
        many => format!("{name}, {many} need you"),
    };
    let inner = col()
        .gap(SPACE_1)
        .align(Align::Center)
        .child(sign(glyph, AVATAR, ink))
        .child(controls::words(name, SIZE_SMALL, LEADING_SMALL, ink).weight(500));
    side_row(app, n, key.to_owned(), &says, active)
        .size(RAIL_TILE, RAIL_TILE)
        .pad(0.0)
        .justify(Justify::Center)
        .on_press(move |app: &mut App| match screen {
            Screen::Activity => app.activity(),
            _ => app.go(screen),
        })
        .child(inner)
        .children((needs > 0).then(|| {
            row()
                .key("needs-badge")
                .absolute()
                .top(SPACE_1)
                .right(SPACE_1)
                .h(LEADING_SMALL)
                .min_w(LEADING_SMALL)
                .pad_xy(SPACE_1, 0.0)
                .radius(RADIUS_PILL)
                .fill(n.lit)
                .center()
                .child(
                    controls::words(needs.to_string(), SIZE_SMALL, LEADING_SMALL, n.on_lit)
                        .weight(WEIGHT_STRONG),
                )
        }))
}

/// The rail at the window's start: the window's own buttons, Bate's mark, and the pages that are of
/// no one bot. It is the mark's night in both schemes.
fn rail(app: &App, k: &Tokens) -> V {
    let n = Tokens::of(weft::Scheme::Dark);
    let pages = |list: Vec<V>| {
        col()
            .gap(SPACE_1)
            .align(Align::Center)
            .shrink(0.0)
            .children(list)
    };
    let rail = col()
        .key("rail")
        .w(RAIL_W)
        .shrink(0.0)
        .align(Align::Center)
        .fill(RAIL.of(k.scheme))
        .child(
            el().key("side-bar")
                .titlebar()
                .w_full()
                .h(TITLEBAR_H)
                .shrink(0.0),
        )
        .child(
            col()
                .pad_xy(0.0, SPACE_3)
                .shrink(0.0)
                .child(crate::icons::mark(SPACE_6)),
        )
        .child(pages(vec![
            rail_tile(app, &n, "today", "Today", Glyph::Clock, Screen::Today, 0),
            rail_tile(
                app,
                &n,
                "activity",
                "Activity",
                Glyph::Inbox,
                Screen::Activity,
                app.needs(),
            ),
        ]))
        .child(el().grow(1.0))
        .child(pages(vec![
            rail_tile(
                app,
                &n,
                "addons",
                "Add-ons",
                Glyph::Blocks,
                Screen::Addons,
                0,
            ),
            rail_tile(
                app,
                &n,
                "settings",
                "Settings",
                Glyph::Gear,
                Screen::Settings,
                0,
            ),
        ]))
        .child(el().h(SPACE_3).shrink(0.0));
    pointed::list(app, rail)
}

/// How many of a bot's conversations the sidebar lists; the header's chip has them all.
const LISTED: usize = 8;

/// `.talks`: the open bot's conversations, the pinned first and then the newest, a few of them.
fn talks(app: &App, k: &Tokens) -> Option<V> {
    let state = &app.state;
    let open = state.open.as_ref()?;
    if state.conversations.is_empty() {
        return None;
    }
    let mut list = col().gap(SPACE_0).shrink(0.0);
    for c in conversations::recent(&state.conversations, LISTED) {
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
                app,
                k,
                format!("talk-{}", c.id),
                conversations::label(c),
                current,
            )
            .tip(conversations::label(c))
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &id);
                act.focus(COMPOSER);
            })
            .child(name_text(conversations::label(c), current, k))
            .child(
                text(said)
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING)
                    .color(k.fg_muted)
                    .shrink(0.0),
            ),
        );
    }
    let live = state.conversations.iter().filter(|c| !c.archived).count();
    if live > LISTED {
        let says = format!("All {live} conversations…");
        list = list.child(
            side_row(app, k, "talks-all".to_owned(), &says, false)
                .on_press(|app: &mut App| {
                    if app.screen != Screen::Chat {
                        app.go(Screen::Chat);
                    }
                    app.toggle(Popover::Conversations);
                })
                .child(controls::words(&says, SIZE_SMALL, LEADING, k.fg_muted)),
        );
    }
    // Their words start under the bot's name: the step in is what ties them to it.
    Some(
        col()
            .shrink(0.0)
            .gap(SPACE_0)
            .pad_edges(Edges {
                top: SPACE_1,
                right: 0.0,
                bottom: SPACE_2,
                left: AVATAR_LIST + SPACE_2,
            })
            .child(list),
    )
}

/// The first thing in the sidebar: what opens the command palette, shaped as the field it is.
fn search_field(k: &Tokens) -> V {
    row()
        .key("search")
        .role(Role::Button)
        .label("Search and commands")
        .h(FIELD_H)
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_soft_2)
        .hover_fill(k.bg_soft_3)
        .animate(Motion::ease(FAST))
        .align(Align::Center)
        .child(
            weft::icon(weft::Builtin::Search)
                .size(ICON)
                .color(k.fg_muted)
                .el(),
        )
        .child(
            controls::words("Search", SIZE_UI, LEADING, k.fg_muted)
                .w(0.0)
                .grow(1.0),
        )
        .child(controls::words("⌘K", SIZE_SMALL, LEADING, k.fg_muted))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .on_press(|app: &mut App| crate::palette::open(app))
}

fn sidebar(app: &App, cx: &Cx, k: &Tokens) -> V {
    let state = &app.state;
    let lists = nav::sidebar(&state.bots, &state.projects);
    let mut projects = col().gap(SPACE_0).shrink(0.0);
    for (p, members) in &lists.projects {
        let project = &state.projects[*p];
        let order = reorder(app, &format!("project-{}", project.id), members);
        // The project's row and its bots' list touch: they are one `li`.
        projects = projects.child(
            col()
                .shrink(0.0)
                .gap(SPACE_0)
                .child({
                    let id = project.id.clone();
                    let current = app.screen.of_project()
                        && app.project.as_deref() == Some(project.id.as_str());
                    side_row(
                        app,
                        k,
                        format!("project-{}", project.id),
                        &project.name,
                        current,
                    )
                    .on_press(move |app: &mut App| app.open_project(&id))
                    .child(sign_icon(
                        Glyph::Folder,
                        if current { k.fg } else { k.fg_muted },
                    ))
                    .child(name_text(&project.name, current, k))
                })
                .child(
                    col().gap(SPACE_0).children(
                        members
                            .iter()
                            .enumerate()
                            .map(|(i, &b)| bot_row(app, cx, k, &state.bots[b], &order, i)),
                    ),
                ),
        );
    }
    let rooms = col()
        .gap(SPACE_0)
        .shrink(0.0)
        .children(app.rooms.list.iter().map(|room| {
            let current =
                app.screen.of_project() && app.project.as_deref() == Some(room.id.as_str());
            let id = room.id.clone();
            side_row(app, k, format!("room-row-{}", room.id), &room.name, current)
                .on_press(move |app: &mut App| crate::rooms::open(app, &id))
                .child(sign_icon(
                    Glyph::CircleDot,
                    if current { k.fg } else { k.fg_muted },
                ))
                .child(name_text(&room.name, current, k))
        }));
    let order = reorder(app, "loose", &lists.loose);
    let loose = col().gap(SPACE_0).shrink(0.0).children(
        lists
            .loose
            .iter()
            .enumerate()
            .map(|(i, &b)| bot_row(app, cx, k, &state.bots[b], &order, i)),
    );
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
    let mut above = col().shrink(0.0).gap(SPACE_4);
    let rooms_heading = heading(
        "Rooms",
        add_button(
            k,
            "new-room",
            "New room",
            "New room of chosen bots",
            |app: &mut App, _| crate::rooms::ask(app, None),
        ),
        k,
    );
    // With a room to open they stand first, so that the open one stays in sight; with none, the
    // way to make one waits under the bots. A heading and its rows are one block: the column's
    // gap parts the blocks, not a heading from what it heads.
    let first = !app.rooms.list.is_empty();
    let mut rooms = Some(col().gap(SPACE_0).child(rooms_heading).child(rooms));
    if first && let Some(rooms) = rooms.take() {
        above = above.child(rooms);
    }
    above = above
        .child(
            col()
                .gap(SPACE_0)
                .child(heading(
                    "Projects",
                    add_button(
                        k,
                        "new-project",
                        "New project",
                        "New project",
                        |app: &mut App, _| crate::projects::ask_new(app),
                    ),
                    k,
                ))
                .child(projects),
        )
        .child(
            col()
                .gap(SPACE_0)
                .child(heading(
                    "Bots",
                    add_button(
                        k,
                        "new-bot",
                        "New bot",
                        "New bot (⌘N)",
                        |app: &mut App, act| crate::palette::new_bot(app, act),
                    ),
                    k,
                ))
                .child(loose),
        );
    if let Some(rooms) = rooms {
        above = above.child(rooms);
    }
    let rows = col()
        .key("sidebar")
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .on_scroll(|app: &mut App, at| app.pointed.scrolled(at.offset.y))
        .pad_edges(Edges {
            top: SPACE_2,
            right: SPACE_2,
            bottom: SPACE_5,
            left: SPACE_2,
        })
        .child(above);
    // A row that is only half in sight fades out: there is more to scroll. At the end the
    // padding under the last row is what the fade lies on.
    let rows = col().grow(1.0).h(0.0).child(rows).child(
        el().absolute()
            .left(0.0)
            .right(0.0)
            .bottom(0.0)
            .h(SPACE_5)
            .linear_gradient(180.0, [(0.0, k.bg_side.with_alpha(0.0)), (1.0, k.bg_side)]),
    );
    let list = col()
        .w(0.0)
        .grow(1.0)
        .fill(k.bg_side)
        // On the line of the window's buttons and of the head of the page. It moves the window too.
        .child(
            row()
                .key("list-bar")
                .titlebar()
                .h(TITLEBAR_H)
                .shrink(0.0)
                .pad_edges(Edges {
                    top: 0.0,
                    right: SPACE_2,
                    bottom: 0.0,
                    left: SPACE_4,
                })
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .child(
                    text("Bate")
                        .role(Role::Heading)
                        .font_size(SIZE_HEAD)
                        .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
                        .line_height(LEADING_HEAD)
                        .weight(WEIGHT_STRONG)
                        .color(k.fg),
                )
                .children(start),
        )
        .child(
            col()
                .shrink(0.0)
                .pad_xy(SPACE_2, 0.0)
                .child(search_field(k)),
        )
        .child(rows)
        .children((!state.bots.is_empty()).then(|| pause_all(app, k)));
    row().child(rail(app, k)).child(pointed::list(app, list))
}

/// The controls for all bots, under the sidebar's rows and in the look of them, and what the
/// last press did. Each row is one command: Resume all stands over the other row while a bot is
/// paused, and Pause all, once no bot is left to pause, says so and cannot be pressed. It never
/// turns into Resume, so a second press where the first was resumes nothing.
fn pause_all(app: &App, k: &Tokens) -> V {
    let idle = !app.state.pages.saves.busy(crate::palette::PAUSE);
    let running = app.state.bots.iter().any(|b| !b.paused);
    let paused = app.state.bots.iter().any(|b| b.paused);
    let can_pause = idle && running;
    let says = if running {
        "Pause all"
    } else {
        "All bots paused"
    };
    let key = "pause-all".to_owned();
    // What cannot be pressed has no fill under the pointer, and gives up the one it had.
    let main = if can_pause {
        side_row(app, k, key, says, false)
            .on_press(|app: &mut App| crate::palette::pause(app, None, true))
    } else {
        side_line(app, k, key, says, false)
            .opacity(0.6)
            .cursor(Cursor::Default)
            .on_hover(|app: &mut App, _| app.pointed.forget())
    }
    .disabled(!can_pause)
    // The press that turns it off leaves the focus on it.
    .focus_when_disabled()
    .child(
        weft::icon(weft::Builtin::Pause)
            .size(ICON)
            .color(k.fg_muted)
            .el(),
    )
    .child(name_text(says, false, k));
    let resume = paused.then(|| {
        let resume = side_row(app, k, "resume-all".to_owned(), "Resume all", false)
            .disabled(!idle)
            .child(
                weft::icon(weft::Builtin::Play)
                    .size(ICON)
                    .color(k.fg_muted)
                    .el(),
            )
            .child(name_text("Resume all", false, k));
        if idle {
            resume.on_press(|app: &mut App| crate::palette::pause(app, None, false))
        } else {
            resume
        }
    });
    col()
        .key("pause-bar")
        .shrink(0.0)
        .gap(SPACE_0)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_2,
            bottom: SPACE_2,
            left: SPACE_2,
        })
        .children(resume)
        .child(main)
        .children(today::pause_report(app).into_iter().map(|says| {
            text(says)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .pad_xy(SPACE_2, 0.0)
        }))
}

// ---- The sheet: the header, the conversation, the message box ----

fn sheet(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut s = col().key("sheet").grow(1.0).w(0.0).fill(k.bg).clip();
    // With no sidebar beside it the sheet has the window's own buttons on it.
    if narrow(cx) && cx.titlebar_inset().height > 0.0 {
        s = s.child(el().key("sheet-bar").titlebar().h(TITLEBAR_H).shrink(0.0));
    }
    if !app.connected() {
        s = s.child(note("Connecting to the service…", k));
        if let Some(why) = &app.shell.service_note {
            s = s.child(note(why, k).key("service-note"));
        }
    }
    if let Some(error) = &app.state.error {
        s = s.child(banner(error, k));
    }
    if let Some((notice, dismiss_key)) = app.version_notice() {
        s = s.child(version_banner(&notice, dismiss_key, k));
    }
    match app.screen {
        // With no model to answer with, the first screen is the card that gets one.
        Screen::Today if crate::first_run::showing(app) => {
            return s.child(crate::first_run::body(cx, app, k));
        }
        Screen::Today => return s.child(today::view(app, cx, k)),
        Screen::Activity => {
            return s
                .child(plain_header(
                    app,
                    cx,
                    k,
                    "Activity",
                    "What your bots are doing and what needs you.",
                    activity::header_tabs(app, k),
                ))
                .child(activity::body(cx, app, k));
        }
        Screen::Settings => {
            return s
                .child(plain_header(
                    app,
                    cx,
                    k,
                    "Settings",
                    "How Bate works on this Mac.",
                    Vec::new(),
                ))
                .child(settings::screen(app, cx, k));
        }
        Screen::Addons => return s.child(addons::screen(app, cx, k)),
        Screen::BotSettings => {
            let Some(bot) = app.bot() else {
                return s.child(note("Loading…", k));
            };
            return s
                .child(header(app, cx, bot, k))
                .child(bot_settings::screen(app, cx, k, bot));
        }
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
        Screen::Routines | Screen::Memory | Screen::Channels => {
            let Some(bot) = app.bot() else {
                return s.child(note("Loading…", k));
            };
            let body = match app.screen {
                Screen::Routines => crate::routines::body(app, cx, k, bot),
                Screen::Memory => crate::memory::body(app, cx, k, bot),
                _ => crate::channels::body(app, cx, k, bot),
            };
            return s.child(header(app, cx, bot, k)).child(body);
        }
        Screen::Room
        | Screen::ProjectBots
        | Screen::Surfaces
        | Screen::ProjectMemory
        | Screen::ProjectSettings => {
            let Some(project) = app.project() else {
                return s.child(note("Loading…", k));
            };
            let body = match app.screen {
                Screen::Room => crate::room::body(app, cx, k, project),
                Screen::ProjectBots => crate::project_bots::body(app, cx, k, project),
                Screen::Surfaces => crate::surfaces::body(app, cx, k, project),
                Screen::ProjectMemory => crate::memory::project_body(app, cx, k, project),
                _ => crate::project_settings::body(app, cx, k, project),
            };
            let head = if crate::rooms::is_room(&project.id) {
                crate::rooms::header(app, cx, k, project)
            } else {
                pages::project_header(app, cx, k, project)
            };
            return s.child(head).child(body);
        }
        Screen::Chat => {}
    }
    let Some(bot) = app.bot() else {
        if app.state.open.is_some() {
            return s.child(note("Loading…", k));
        }
        return s.child(crate::first_run::body(cx, app, k));
    };
    let mut head = header(app, cx, bot, k);
    if let Some(find) = talk::find_bar(app, k) {
        // Group the find bar with the header so opening or closing it does not shift the
        // composer's sibling position in the sheet and drop its focus on reconcile.
        head = col().shrink(0.0).child(head).child(find);
    }
    let mut s = s.child(head);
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
    if let Some(strip_panel) = crate::filmstrip::panel(app, cx, k) {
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
    if let Some(attached) = lists::attached(app, k) {
        waiting = waiting.child(column_in(lane, attached));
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

/// The header of a page with no tabs and no face.
fn plain_header(app: &App, cx: &Cx, k: &Tokens, title: &str, line: &str, trailing: Vec<V>) -> V {
    pages::header(
        app,
        cx,
        k,
        pages::page_title(k, title),
        Some(pages::line(k, line)),
        trailing,
        None,
    )
}

/// The least room of a page whose header names the bot's project.
const CRUMB_ROOM: f32 = 560.0;
/// The least room of a page whose header says how the bot stands.
const STATE_ROOM: f32 = 480.0;

/// The header of a bot's pages: the project's name before the bot's face and name, how the bot
/// stands under them, the conversation's chip at the end of the chat, and the pages as tabs.
pub(crate) fn header(app: &App, cx: &Cx, bot: &Bot, k: &Tokens) -> V {
    let mut who = row().align(Align::Center).min_w(0.0);
    // In one bar the list beside it already says whose project the bot is in.
    let bar = pages::one_bar(app, cx);
    // Beside a pane the page can be too short for more than the bot's name and the list's chip.
    let room = page_room(app, cx);
    if let Some(project) = (bot.project.as_ref()).filter(|_| !bar && room >= CRUMB_ROOM) {
        who = who.child(crate::projects::crumb(k, project));
    }
    who = who.child(pages::title(
        k,
        &bot.name,
        Some(avatar(bot, if bar { AVATAR_CHAT } else { AVATAR }, k)),
    ));
    let stands = match nav::row_state(bot, app.state.unread.contains(&bot.id)) {
        RowState::Working => "Working…",
        RowState::Waiting => "Waiting for you",
        RowState::Paused => "Paused",
        RowState::Unread | RowState::Idle => "Ready",
    };
    let mut trailing = Vec::new();
    if app.screen == Screen::Routines {
        trailing.extend(crate::routines::head_actions(app, k, bot));
    }
    if let Some(profile) = nav::profile_badge(bot.browser_profile.as_deref()) {
        trailing.push(
            profile_pill_button("header-browser-profile".to_owned(), &short(&profile), k)
                .tip(format!("Browser profile: {profile} — click to switch"))
                .on_press(|app: &mut App| {
                    crate::palette::open_with_query(app, "Switch browser profile");
                }),
        );
    }
    if app.screen == Screen::Chat
        && let Some(chip) = lists::conversation_chip(app, k)
    {
        trailing.push(chip.on_press(|app: &mut App| app.toggle(Popover::Conversations)));
    }
    if app.screen == Screen::BotSettings {
        trailing.push(crate::bot_settings::parts_chip(k));
    }
    pages::header(
        app,
        cx,
        k,
        who,
        (room >= STATE_ROOM).then(|| pages::line(k, stands)),
        trailing,
        pages::tabs(app, cx, k),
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
        Shown::Item(Item::User(said)) => lines(&said.text) * LEADING_BUBBLE + 2.0 * SPACE_5,
        Shown::Item(Item::Reply { text, .. }) => lines(text) * LEADING_CHAT + SPACE_5,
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
            .row_text(|app: &App, i| row_text(app, i)),
        )
        // After the list, not a row of it: a row that is built does not play how it comes in.
        .children(app.show_working().then(|| working_row(cx, k)));
    // Each conversation has a scroll view of its own, which starts at its end: the place the
    // last one was read at is not shown for a frame.
    col().key(format!("log-{key}")).grow(1.0).h(0.0).child(log)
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
            inner = inner.role(Role::Group).label("You").pad_xy(0.0, SPACE_2);
            for c in user_message(app, cx, said, &k) {
                inner = inner.child(c);
            }
        }
        Shown::Item(Item::Reply { id, text }) => {
            let actions = tray(vec![
                copy_button(
                    format!("copy-reply-{id}"),
                    "Copy the reply",
                    text.clone(),
                    &k,
                ),
                read_button(app, *id, text, &k),
            ]);
            inner = inner.child(reply(app, cx, *id, text));
            // The newest reply's actions are under it, to be seen. While it is still being
            // written the dots under it hold about that room. An older one's lie over its
            // end while it is pointed at, so that reading is not broken by a row of buttons.
            inner = inner.child(if newest && !live {
                actions.align_self(Align::Start)
            } else {
                actions
                    .absolute()
                    .bottom(0.0)
                    .right(0.0)
                    .fill(k.bg_soft)
                    .show_on_hover()
                    .animate(Motion::ease(FAST))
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
            inner = inner.child(crate::handover::helpers(app, &k, *id, parts, going, room));
        }
        Shown::Item(item) => inner = inner.child(line(cx, app, item, latest, &k)),
    }
    if let Some(files) = crate::turn_files::chips(app, i, &k) {
        inner = inner.child(files);
    }
    let mut frame = column(inner);
    if app.talk.find.marked == Some(item.id()) {
        frame = frame.child(talk::marked(&k));
    }
    if person {
        // A message of the person's starts a turn: more room above it.
        return col()
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0))
            // A line across the column parts one turn from the next.
            .children((i > 0).then(|| turn_rule(&k)))
            .child(frame);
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

/// The room the actions of a message of the person's and its time take at most.
const ACTIONS_W: f32 = 240.0;
/// The longest message set as a title, in characters.
const ASK_TITLE: usize = 140;

/// What the person asked, as the title of the turn the answer stands under, and how high a line of
/// it is: a short one is set as a title is, a longer one as text to read.
pub(crate) fn asked(typed: &str, k: &Tokens) -> (V, f32) {
    let short = typed.chars().count() <= ASK_TITLE && !typed.trim_end().contains('\n');
    let body = text(typed.to_owned()).color(k.fg);
    if short {
        (
            body.font_size(SIZE_CHAT_HEAD)
                .letter_spacing(SIZE_CHAT_HEAD * TRACKING_HEAD)
                .line_height(LEADING_CHAT_HEAD)
                .weight(WEIGHT_STRONG),
            LEADING_CHAT_HEAD,
        )
    } else {
        (
            body.font_size(SIZE_BUBBLE)
                .line_height(LEADING_BUBBLE)
                .weight(500),
            LEADING_BUBBLE,
        )
    }
}

/// The line across the column that parts one turn from the next.
pub(crate) fn turn_rule(k: &Tokens) -> V {
    column(el().h(1.0).fill(k.border)).pad_edges(Edges {
        top: 0.0,
        right: SPACE_5,
        bottom: SPACE_4,
        left: SPACE_5,
    })
}

/// The foot of a conversation's page, from side to side under its line: where the person writes.
/// The page of a fresh conversation, which is centred, has `boxed` alone in the same place, so that
/// the focus in it is kept when the first message goes.
pub(crate) fn foot(k: &Tokens, docked: bool, boxed: V) -> V {
    let lane = if docked {
        // The words, the first sign and the last button stand on the column's edges: the box goes
        // past them by what it keeps round them.
        // The words are 16 px into the box, the last button 8.
        column_in(THREAD_W + SPACE_4 + SPACE_2, boxed).pad_edges(Edges {
            top: 0.0,
            right: SPACE_5 - SPACE_2,
            bottom: 0.0,
            left: SPACE_5 - SPACE_4,
        })
    } else {
        column(boxed)
    };
    let (line, fill, end) = if docked {
        (1.0, k.bg_side, SPACE_1)
    } else {
        (0.0, Color::TRANSPARENT, 0.0)
    };
    col()
        .shrink(0.0)
        .fill(fill)
        .child(el().h(line).w_full().shrink(0.0).fill(k.border))
        .child(lane)
        .child(el().h(end).shrink(0.0))
}

fn user_message(app: &App, cx: &Cx, said: &Said, k: &Tokens) -> Vec<V> {
    let (typed, files) = chat::attached(&said.text);
    let long = chat::is_long(typed);
    let whole = app.whole.get(&said.id).copied().unwrap_or(false);
    let (mut body, line) = asked(typed, k);
    if said.past {
        body = body.opacity(0.5);
    }
    // The actions lie over the end of the first line while it is pointed at: where there is room for
    // it, the words end before them, so that none is covered.
    let room = column_room(app, cx) - ACTIONS_W;
    let mut words_box = col().clip().child(body);
    if room >= ACTIONS_W {
        words_box = words_box.max_w(room);
    }
    if long && !whole {
        words_box = words_box.h(BUBBLE_FOLDED_H);
    }
    let mut out = Vec::new();
    if !files.is_empty() {
        out.push(
            wrap_row().gap(SPACE_1).line_gap(SPACE_1).children(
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
    // and not for an installed agent's.
    if !said.past && !on_its_way && app.can_go_back() {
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
                    .tip("Retry: send it again")
                    .on_press(move |app: &mut App| app.retry(&retry.0, &retry.1)),
            )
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
    if typed.is_empty() {
        out.push(meta);
        return out;
    }
    out.push(
        col()
            .key(format!("said-{}", said.id))
            .w_full()
            .child(words_box)
            .child(
                meta.absolute()
                    .top((line - CONTROL_H_SMALL) / 2.0)
                    .right(0.0)
                    .fill(k.bg),
            ),
    );
    out.extend(more);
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
                    // A link to a file in the bot's folder opens in the pane.
                    (Some(path), Some(bot)) => crate::pane::show_file(app, &bot, &path),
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
    md.view(cx)
}

/// `.item.working`: three dots and a word under the last message while the bot works.
fn working_row(cx: &Cx, k: &Tokens) -> V {
    column(col().pad_xy(0.0, SPACE_2).child(working(cx, k)))
}

pub(crate) fn working(cx: &Cx, k: &Tokens) -> V {
    row()
        .role(Role::Status)
        .label("Working…")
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
            text("Working…")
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
            .build(cx)
    })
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
    controls::kit_cx(k.scheme, |cx| {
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

/// The head of a fold, as weft's disclosure row draws one: the chevron, a glyph where it says
/// something, and the words. [`controls::fold`] makes it the control, with its keys and its states.
fn fold_head(mark: Option<V>, words: &str, open: bool, k: &Tokens) -> V {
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
                left: SPACE_4,
            })
            .children(
                parts
                    .iter()
                    .map(|part| part_row(app, part, alone, going, room - SPACE_4, k)),
            )
    };
    let fold = controls::fold(
        format!("run-{id}"),
        head,
        open,
        move |app: &mut App, to| {
            app.runs.insert(id, to);
            crate::call_pictures::ask_open(app);
        },
        body,
    );
    let chips = crate::turn_files::listed_from(app, at);
    match changes::changed(app, id, turn_id, parts, chips, k) {
        // Shut, the changes are at the end of the row; open, under the card.
        Some(changed) if !open => wrap_row()
            .gap(SPACE_2)
            .align(Align::Center)
            .child(fold)
            .child(changed),
        Some(changed) => col().child(fold).child(changed),
        None => col().child(fold),
    }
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
fn part_row(app: &App, part: &Part, alone: bool, live: bool, room: f32, k: &Tokens) -> V {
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
        Part::Tool(call) => call_row(app, call, alone, live, room, k),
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
        let line =
            (given.is_some() && output.is_some()).then(|| el().h(1.0).shrink(0.0).fill(k.border));
        // One frame for both, with a line between them.
        let block = col()
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .clip()
            .children(given)
            .children(line)
            .children(output.map(|o| detail(app, format!("call-{id}:output"), "Output", o, k)));
        col()
            .gap(SPACE_1)
            .pad_edges(FOLDED)
            .child(block)
            .children(crate::call_pictures::shown(app, id, &call.pictures, k))
    };
    let out = controls::fold(
        format!("call-{id}"),
        head,
        open,
        move |app: &mut App, to| {
            app.calls.insert(id, to);
            crate::call_pictures::ask_open(app);
        },
        shown,
    );
    // Undo is at the end of the call's first line, and wraps under it when the line is narrow.
    match changes::undo(app, call, k) {
        Some(undo) => wrap_row()
            .gap(SPACE_2)
            .align(Align::Start)
            .child(out.w(POPOVER_W / 3.0).grow(1.0))
            .child(undo),
        None => out,
    }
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
            _ => {
                let aborted = reason == "aborted";
                let (sign_ink, ink, words) = if aborted {
                    (k.fg_muted, k.fg_muted, "Stopped.".to_owned())
                } else {
                    let why = error.as_deref().unwrap_or(reason);
                    (k.danger, k.fg, format!("The reply failed: {why}"))
                };
                let mut r = row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(sign(Glyph::CircleAlert, 14.0, sign_ink))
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
                .pad_xy(SPACE_4, SPACE_3)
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
const ATTACH_KINDS: &str = "Attach files, up to 25 MiB each. Bots read text and code, PDF, .docx, .xlsx, .pptx, and PNG, JPEG, GIF or WebP pictures up to 5 MiB.";

/// `.composer`: a box that stands out from the sheet at the log's foot, with the words in the
/// first row and the one round button under them, at the end.
fn composer(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let working = app.working();
    let agent = bot.agent.as_ref().is_some_and(|a| !a.is_empty());
    let placeholder = if app.dropping {
        "Drop the files here to attach them".to_owned()
    } else if bot.paused {
        "Resume the bot to send a message".to_owned()
    } else if !app.state.questions.is_empty() && !agent {
        "Or say what to do instead: that denies the request".to_owned()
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
        .on_change(|app: &mut App, _, new| app.type_composer(new))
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
        .pad_xy(SPACE_2, SPACE_1)
        .font_size(SIZE_HEAD)
        .line_height(LEADING_CHAT_HEAD)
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
    .tip(dictate_tip)
    .on_press_with(|app: &mut App, act| {
        app.toggle_voice_ptt(act);
    });
    let plan_toggle = (!agent).then(|| {
        let on = app.plan_mode;
        controls::button(
            k,
            "plan-mode-toggle".to_owned(),
            if on {
                "Plan mode on: read-only planning turn"
            } else {
                "Plan mode off"
            },
            false,
        )
        .role(Role::Checkbox)
        .checked(on)
        .h(FIELD_H)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_1)
        .fill(if on { k.bg_current } else { Color::TRANSPARENT })
        .hover_fill(if on { k.bg_current } else { k.bg_hover })
        .tip(if on {
            "Plan mode on: read-only planning turn. Click to return to normal mode."
        } else {
            "Plan mode: read-only planning turn without mutating tools"
        })
        .on_press(|app: &mut App| app.toggle_plan_mode())
        .child(sign(
            Glyph::ListChecks,
            SIZE_SMALL,
            if on { k.accent } else { k.fg_muted },
        ))
        .child(
            text(if on { "Plan on" } else { "Plan" })
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .weight(if on { WEIGHT_STRONG } else { 500 })
                .color(if on { k.fg } else { k.fg_muted }),
        )
    });
    let voice_status = voice_status_badge(app, cx, k);
    // What is heard while the person speaks, dimmed: it is not the message until it is text.
    let heard = (!app.voice_partial().is_empty()).then(|| {
        controls::words(
            app.voice_partial(),
            SIZE_HEAD,
            LEADING_CHAT_HEAD,
            k.fg_muted,
        )
        .key(voice::VOICE_PARTIAL)
        .pad_xy(SPACE_2, 0.0)
    });
    // With no way to reach a model there is the sign-in instead of the model.
    let model = (!crate::first_run::signs_in(app, bot))
        .then(|| lists::model_chip(app, k).on_press(|app: &mut App| app.toggle(Popover::Model)));
    let context_ctl = talk::meter(app, cx, k).or_else(|| talk::context_button(app, k));
    // Under a conversation the box is the foot of the page, from side to side; a fresh one, whose
    // page is centred, has it as a tile of its own.
    let docked = !starters::fresh(app);
    // Drawn as weft's input shell draws a field. Not built from it: the shell lays its children in
    // a row, which measured the growing text area at one line.
    let boxed = col()
        .key(BOX)
        .gap(SPACE_1)
        // One inset all round, and the corner of a button with that room round it.
        .pad(SPACE_2)
        .fill(if docked {
            Color::TRANSPARENT
        } else {
            k.bg_soft
        })
        .radius(RADIUS_BUBBLE)
        .shadows(if app.dropping {
            shadow_dropping(k.accent)
        } else {
            Vec::new()
        })
        .child(words)
        .children(heard)
        .child(
            row()
                .gap(SPACE_1)
                .align(Align::Center)
                .child(attach)
                .children(add_list)
                .child(dictate)
                .children(plan_toggle)
                .children(voice_status)
                .child(
                    row()
                        .grow(1.0)
                        .justify(weft::Justify::Center)
                        .children(talk::jump_button(app, k)),
                )
                .children(context_ctl)
                .children(model)
                .children(queue_send)
                .child(button),
        );
    col()
        .shrink(0.0)
        .child(el().h(if docked { SPACE_3 } else { SPACE_2 }).shrink(0.0))
        .child(foot(k, docked, boxed))
}

/// The `+` of the message box: attach files, or teach the bot a task in its browser.
/// The button, and the list it opens.
fn add_menu(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> (V, Option<V>) {
    let shown = app.forms.is_open(ADD_MENU);
    let label = "Attach files or teach a task";
    let mut button = controls::icon(k, ATTACH, label, Glyph::Plus, false, false)
        .tip(ATTACH_TIP)
        .on_press(|app: &mut App| app.forms.toggle(ADD_MENU));
    if shown {
        button = button.expanded(true);
    }
    let list = shown.then(|| {
        let id = bot.id.clone();
        // A recording takes the person's clicks in the browser a turn would be driving.
        let teach = format!("Teach {} a task…", bot.name);
        let (teach, off) = if bot.recording {
            (format!("{teach} (already recording)"), true)
        } else if app.working() || bot.busy {
            (format!("{teach} (after this reply)"), true)
        } else {
            (teach, false)
        };
        let items = vec![
            weft::MenuItem::new("Attach files…")
                .on_press_with(|app: &mut App, act| app.choose_files(act)),
            weft::MenuItem::new(teach)
                .disabled(off)
                .on_press(move |app: &mut App| crate::skills::teach(app, &id)),
        ];
        weft::menu(cx, "add-menu", ATTACH, items, |app: &mut App| {
            app.forms.set_open(ADD_MENU, false)
        })
    });
    (button, list)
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

#[cfg(test)]
mod tests {
    use super::{ROW_GUESS, row_estimate};
    use crate::chat::{Item, Said, Shown};

    #[test]
    fn a_row_of_another_bots_prompt_is_guessed_as_a_card() {
        let said = |nonce: &str| {
            row_estimate(&Shown::Item(Item::User(Said {
                nonce: nonce.to_owned(),
                text: "A long line of an answer.\n".repeat(200),
                ..Said::default()
            })))
        };
        assert_eq!(said("answer-3"), ROW_GUESS);
        assert!(said("n1") > ROW_GUESS * 10.0);
    }
}
