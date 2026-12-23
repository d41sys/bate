//! The command palette (⌘K, `Palette.tsx`): a modal sheet with a search box over groups of lines.
//! Until something is typed it lists the five lines picked last (`recent.ts`; with none, the
//! commands); typing lists every command, bot, project and page that matches and, from two
//! characters, the words found in the conversations of every bot (`search`). Arrows choose, Enter
//! runs, Esc closes.
//!
//! The lines and the rules for them are in [`nav`]; this module is what the window keeps (what is
//! typed, which line is chosen, what the search found), what a line does, and how it is drawn.
//! The page keeps the lines picked last in `localStorage`; the window keeps them in a file under
//! the app's home, so that they outlast it, and a made-up world keeps none.

use crate::addons::Tab;
use crate::app::{App, COMPOSER, Screen};
use crate::controls::{mono, words};
use crate::conversations;
use crate::forms::{self, Kind};
use crate::nav::{self, BotPage, Choice, Do, Front, Hit, Hits, ProjectPage};
use crate::settings::{self, Section};
use crate::tokens::*;
use crate::view::avatar;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use weft::{
    Act, Align, Cursor, Cx, El, Placement, Role, Shadow, Window, col, el, overlay, row, text,
    text_field,
};

type V = El<App>;

/// The scrim that closes the palette, and the panel in it.
pub const SCRIM: &str = "palette-scrim";
pub const PANEL: &str = "palette-panel";
/// The search box, and the list of lines under it.
pub const INPUT: &str = "palette-input";
pub const LIST: &str = "palette-list";
/// The button that empties the box when nothing matches.
pub const CLEAR: &str = "palette-clear";
/// The status line while the conversations are searched, and the line that says why they could not be.
pub const SEARCHING: &str = "palette-searching";
pub const FAILED: &str = "palette-failed";

/// The key of the read that searches the conversations.
const SEARCH: &str = "palette:search";
/// The keys of the changes the sidebar and the palette make: a refusal of one is the red banner's,
/// as the page says it.
pub const PAUSE: &str = "nav:pause";
pub const ORDER: &str = "nav:order";
pub const PROFILE: &str = "nav:profile";
/// How many hits the search is asked for.
const LIMIT: u32 = 20;
/// The part of the window's height above the panel (`margin: 12vh auto 0`).
const ABOVE: f32 = 0.12;
/// The search box: a line of its text with `--space-4` over and under it.
pub const INPUT_H: f32 = LEADING + 2.0 * SPACE_4;

/// The key of the line `i`.
pub fn option_key(i: usize) -> String {
    format!("palette-{i}")
}

/// How long typing pauses before the conversations are searched for what was typed (`Palette.tsx`:
/// 200 ms), so that a word typed quickly is one search, not one for each letter.
pub const TYPING_PAUSE: Duration = Duration::from_millis(200);

/// What the window keeps for the palette, the menu of a bot's row and the windows it opened.
#[derive(Default)]
pub struct Page {
    pub open: bool,
    pub query: String,
    /// How long typing must pause before the search is asked for; none is [`TYPING_PAUSE`].
    pause: Option<Duration>,
    /// Counts what was typed: a pause that ends for an older count asks for nothing.
    round: u64,
    /// The words were typed and the pause has not ended: nothing is asked of the service yet.
    waiting: bool,
    /// The line chosen, as the arrows left it (the last line when it is past them).
    pub at: usize,
    hits: Vec<Hit>,
    searching: bool,
    failed: Option<String>,
    /// The keys of the lines picked last, newest first.
    recent: Vec<String>,
    /// The file `recent` is kept in; none in a made-up world.
    store: Option<PathBuf>,
    /// The bot whose row menu is open.
    pub menu: Option<String>,
    /// The folder the window keeps things in; none in a made-up world.
    pub home: Option<PathBuf>,
    /// The windows this one opened, kept so that a test can drive them and the app can tell which are open.
    pub windows: Vec<Window<App>>,
}

impl Page {
    /// How long typing must pause before the conversations are searched.
    pub fn pause(&self) -> Duration {
        self.pause.unwrap_or(TYPING_PAUSE)
    }

    /// A pause of `pause` instead of [`TYPING_PAUSE`]: a test that is to end the pause itself
    /// ([`pause_over`]) makes it long.
    pub fn set_pause(&mut self, pause: Duration) {
        self.pause = Some(pause);
    }

    /// What was typed last: the number a pause ends for ([`pause_over`]).
    pub fn round(&self) -> u64 {
        self.round
    }

    /// Words were typed, and the pause before they are searched for has not ended.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The lines picked last are kept in `file`, and read from it now.
    pub fn keep_in(&mut self, file: PathBuf) {
        self.store = Some(file);
        self.reload();
    }

    /// The lines picked last, newest first.
    pub fn recent(&self) -> &[String] {
        &self.recent
    }

    /// Reads the file again: another window may have picked since.
    fn reload(&mut self) {
        if let Some(file) = &self.store {
            self.recent = std::fs::read_to_string(file)
                .map(|text| nav::parse_recent(&text))
                .unwrap_or_default();
        }
    }

    fn remember(&mut self, key: &str) {
        self.recent = nav::remember(&self.recent, key);
        let Some(file) = &self.store else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // A file that cannot be written only means the list is not kept.
        if let Ok(text) = serde_json::to_string(&self.recent) {
            let _ = std::fs::write(file, text);
        }
    }

    /// The windows still open, the oldest first.
    pub fn open_windows(&self) -> impl Iterator<Item = &Window<App>> {
        self.windows.iter().filter(|w| w.is_open())
    }
}

/// Something is open over the page that keys do nothing behind: the palette, or the sheet of an
/// add-on.
pub fn covered(app: &App) -> bool {
    app.palette.open || app.addons.sheet.is_some()
}

/// ⌘K: the palette opens, with nothing typed.
pub fn open(app: &mut App) {
    app.drawer = false;
    open_with_query(app, "");
}

/// Opens the palette pre-filtered to `query` without triggering a conversation search.
pub fn open_with_query(app: &mut App, query: &str) {
    if covered(app) {
        return;
    }
    app.close_popover();
    app.palette.menu = None;
    app.palette.reload();
    let p = &mut app.palette;
    p.open = true;
    p.query = query.to_owned();
    p.at = 0;
    p.hits.clear();
    p.searching = false;
    p.waiting = false;
    p.round += 1;
    p.failed = None;
}

/// The palette closes (Esc, a press on the scrim, a line was chosen).
pub fn close(app: &mut App) {
    app.palette.open = false;
    app.palette.searching = false;
    app.palette.waiting = false;
    app.palette.round += 1;
    app.state.unwatch(SEARCH);
}

/// What is typed in the box changed: the first line is chosen again, and, once typing pauses
/// ([`TYPING_PAUSE`]), the conversations are searched for the words (a reply to an older search is
/// dropped: the newest wins). The line that says they are searched shows at once.
pub fn typed(app: &mut App, words: &str) {
    app.palette.query = words.to_owned();
    app.palette.at = 0;
    app.palette.failed = None;
    app.palette.round += 1;
    app.state.unwatch(SEARCH);
    match nav::search_words(words) {
        None => {
            app.palette.hits.clear();
            app.palette.searching = false;
            app.palette.waiting = false;
        }
        Some(_) => {
            app.palette.searching = true;
            app.palette.waiting = true;
            wait_for_pause(app);
        }
    }
}

/// The pause is awaited on a thread that wakes the window through its proxy when it ends; a window
/// with none (no event loop) asks at once.
fn wait_for_pause(app: &mut App) {
    let round = app.palette.round;
    let Some(proxy) = app.proxy().cloned() else {
        pause_over(app, round);
        return;
    };
    let pause = app.palette.pause();
    std::thread::spawn(move || {
        std::thread::sleep(pause);
        proxy.send(move |app: &mut App, _| pause_over(app, round));
    });
}

/// Typing paused for `round` (what [`Page::round`] was when the pause began): the conversations are
/// searched for the words, unless more was typed since, or the palette went.
pub fn pause_over(app: &mut App, round: u64) {
    if !app.palette.open || app.palette.round != round || !app.palette.waiting {
        return;
    }
    app.palette.waiting = false;
    if let Some(found) = nav::search_words(&app.palette.query) {
        let found = found.to_owned();
        app.read_now(SEARCH, "search", json!({"text": found, "limit": LIMIT}));
    }
}

/// What the service said since the last time: the search that was asked for gives its hits or
/// says why it could not, and a refusal of a change the sidebar or the palette made is the red
/// banner's. Run after every line taken in.
pub fn after_lines(app: &mut App) {
    for key in [PAUSE, ORDER, PROFILE] {
        if let Some(failure) = app.state.pages.saves.failure(key).cloned() {
            app.state.error = Some(failure.message);
            app.state.pages.saves.clear(key);
        }
    }
    if !app.palette.searching {
        return;
    }
    if let Some(hits) = app.state.pages.value::<Hits>(SEARCH) {
        app.palette.hits = hits.hits;
        app.palette.searching = false;
    } else if let Some(why) = app.state.pages.error(SEARCH).map(str::to_owned) {
        app.palette.hits.clear();
        app.palette.failed = Some(why);
        app.palette.searching = false;
    }
}

/// The lines the palette lists now.
pub fn lines(app: &App) -> Vec<Choice> {
    let state = &app.state;
    let front = Front {
        bot: app.screen.of_bot().then(|| app.bot()).flatten(),
        project: app.screen.of_project().then(|| app.project()).flatten(),
    };
    let all = nav::choices(&state.bots, &state.projects, front);
    let hits = app
        .palette
        .hits
        .iter()
        .map(|h| {
            let when = conversations::when(h.at_ms, app.now, &app.zone);
            nav::hit_choice(h, &state.bots, &when)
        })
        .collect();
    nav::shown(&all, &app.palette.recent, &app.palette.query, hits)
}

/// The place of the chosen line among `n`.
fn chosen(app: &App, n: usize) -> Option<usize> {
    n.checked_sub(1).map(|last| app.palette.at.min(last))
}

/// An arrow: the choice moves `by` lines and stays in sight.
pub fn step(app: &mut App, act: &mut Act, by: i32) {
    let n = lines(app).len();
    let Some(at) = chosen(app, n) else { return };
    let to = (at as i32 + by).clamp(0, n as i32 - 1) as usize;
    app.palette.at = to;
    act.scroll_into_view(option_key(to));
}

/// Enter: the chosen line runs.
pub fn pick_chosen(app: &mut App, act: &mut Act) {
    let n = lines(app).len();
    if let Some(at) = chosen(app, n) {
        pick(app, act, at);
    }
}

/// The line `i` runs: it is remembered (a word found in conversations is not), the palette closes
/// and then it does what it does.
pub fn pick(app: &mut App, act: &mut Act, i: usize) {
    let all = lines(app);
    let Some(line) = all.get(i) else { return };
    if let Some(key) = nav::to_remember(line) {
        app.palette.remember(&key);
    }
    let run = line.run.clone();
    close(app);
    run_it(app, act, run);
}

fn screen_of(page: BotPage) -> Screen {
    match page {
        BotPage::Chat => Screen::Chat,
        BotPage::Routines => Screen::Routines,
        BotPage::Memory => Screen::Memory,
        BotPage::Channels => Screen::Channels,
        BotPage::Settings => Screen::BotSettings,
    }
}

fn project_screen_of(page: ProjectPage) -> Screen {
    match page {
        ProjectPage::Room => Screen::Room,
        ProjectPage::Bots => Screen::ProjectBots,
        ProjectPage::Surfaces => Screen::Surfaces,
        ProjectPage::Memory => Screen::ProjectMemory,
        ProjectPage::Settings => Screen::ProjectSettings,
    }
}

/// What a line of the palette does (`actions` and `choices` of `main.tsx`).
pub fn run_it(app: &mut App, act: &mut Act, run: Do) {
    match run {
        Do::Project(id) => {
            app.open_project(&id);
            app.go(Screen::Room);
        }
        Do::Bot(id) => {
            app.open(&id);
            act.focus(COMPOSER);
        }
        Do::BotPage(page) => {
            if let Some(id) = app.state.open.as_ref().map(|o| o.bot.clone()) {
                app.open(&id);
                app.go(screen_of(page));
                if page == BotPage::Chat {
                    act.focus(COMPOSER);
                }
            }
        }
        Do::ProjectPage(page) => app.go(project_screen_of(page)),
        Do::Find => {
            crate::talk::open_find(app, act);
        }
        Do::NewBot => new_bot(app, act),
        Do::NewProject => crate::projects::ask_new(app),
        Do::NewWindow => crate::window::new_window(app, act),
        Do::Pause(paused) => pause(app, None, paused),
        Do::BrowserProfile { bot, profile } => set_browser_profile(app, &bot, &profile),
        Do::Addons(name) => {
            app.go(Screen::Addons);
            if let Some(tab) = Tab::ALL.iter().copied().find(|t| t.name() == name) {
                crate::addons::show(app, tab);
            }
        }
        Do::Activity => app.activity(),
        Do::Today => app.go(Screen::Today),
        Do::AppSettings => app.go(Screen::Settings),
        Do::Section(id) => {
            if let Some(section) = Section::ALL.iter().copied().find(|s| s.id() == id) {
                settings::open_at(app, act, section);
            }
        }
        Do::Found {
            bot,
            conversation,
            seq,
        } => crate::talk::reach(app, act, &bot, &conversation, seq),
    }
}

/// ⌘N, the sidebar's `+` and the palette's New bot: the page for making a bot, with its first
/// box ready.
pub fn new_bot(app: &mut App, act: &mut Act) {
    app.go(Screen::NewBot);
    act.focus(crate::newbot::NAME);
}

/// One bot's `set_paused`, or (no `bot`) every bot's.
pub fn pause(app: &mut App, bot: Option<&str>, paused: bool) {
    if app.state.pages.saves.busy(PAUSE) {
        return;
    }
    let fields = match bot {
        Some(bot) => json!({"bot": bot, "paused": paused}),
        None => json!({"paused": paused}),
    };
    // What the last press did is not what this one did, should it fail.
    app.state.pages.saves.forget_output(PAUSE);
    app.run(PAUSE, "set_paused", fields, &[]);
}

/// Switches one bot's browser profile (`set_bot` with `browserProfile`).
pub fn set_browser_profile(app: &mut App, bot: &str, profile: &str) {
    app.run(
        PROFILE,
        "set_bot",
        json!({"bot": bot, "browserProfile": profile}),
        &[],
    );
}

/// The sidebar's order is changed: `moved` goes where `onto` is. The list shows it at once, so
/// that a quick second move starts from it; the service keeps the order.
pub fn reorder(app: &mut App, moved: &str, onto: &str) {
    let ids = nav::reordered(&app.state.bots, moved, onto);
    app.state
        .bots
        .sort_by_key(|b| ids.iter().position(|i| *i == b.id));
    app.run(ORDER, "order_bots", json!({"bots": ids}), &[]);
}

/// Alt+↑ and Alt+↓ on a bot's row, or a row dragged: the bot goes `by` places among the bots
/// shown with it.
pub fn move_bot(app: &mut App, id: &str, by: i32) {
    // A drag that went past the end of the list puts the bot at the end.
    let mut by = by;
    while by != 0 {
        if let Some(onto) = nav::neighbour(&app.state.bots, id, by).map(|b| b.id.clone()) {
            reorder(app, id, &onto);
            return;
        }
        by -= by.signum();
    }
}

// ---- Drawing ----

/// `.palette`: the scrim over the window and the panel in it, when the palette is open.
pub fn view(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    if !app.palette.open {
        return Vec::new();
    }
    let (window_w, window_h) = cx.size();
    let lines = lines(app);
    let n = lines.len();
    let at = chosen(app, n);
    let above = ABOVE * window_h;
    // `max-height: calc(100% - 12vh)` of the dialog's room, which has a `--space-4` round it.
    let room = (window_h - 2.0 * SPACE_4 - above).max(0.0);
    let page = &app.palette;

    let mut panel = col()
        .key(PANEL)
        .role(Role::Dialog)
        .label("Command palette")
        .w_full()
        .max_w(THREAD_W)
        .max_h(room)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme))
        .clip()
        .on_press(|_: &mut App| {})
        .child(search_box(app, cx, k, n));
    if let Some(why) = &page.failed {
        panel = panel.child(
            words(format!("Search failed: {why}"), SIZE_UI, LEADING, k.danger)
                .key(FAILED)
                .role(Role::Alert)
                .pad_xy(SPACE_4, SPACE_2)
                .shrink(0.0),
        );
    }
    if n > 0 {
        let mut list = col()
            .key(LIST)
            .role(Role::ListBox)
            .label("Results")
            .scroll_y()
            .shrink(1.0)
            .min_h(0.0)
            .pad_edges(weft::Edges {
                top: SPACE_1,
                right: SPACE_2,
                bottom: SPACE_2,
                left: SPACE_2,
            });
        for (name, at_lines) in nav::groups(&lines) {
            let mut group = col()
                .role(Role::Group)
                .label(name)
                .shrink(0.0)
                .child(group_name(name, k));
            for i in at_lines {
                group = group.child(option(&lines[i], i, Some(i) == at, k));
            }
            list = list.child(group);
        }
        panel = panel.child(list);
    }
    if page.searching {
        panel = panel.child(
            words("Searching conversations…", SIZE_UI, LEADING, k.fg_muted)
                .key(SEARCHING)
                .role(Role::Status)
                .pad_xy(SPACE_4, SPACE_2)
                .shrink(0.0),
        );
    }
    if n == 0 && !page.searching && page.failed.is_none() {
        panel = panel.child(nothing(app, k));
    }

    let scrim = overlay()
        .key(SCRIM)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .placement(Placement::default().margin(0.0))
        .on_dismiss(|app: &mut App| close(app))
        .initial_focus(INPUT)
        .size(window_w, window_h)
        .pad(SPACE_4)
        .fill(k.scrim)
        .align(Align::Center)
        .on_press(|app: &mut App| close(app))
        .child(el().h(above).shrink(0.0))
        .child(panel.enter(crate::controls::rise()));
    vec![scrim]
}

/// `.palette input`: the words, in the title's size with `--space-4` over and under and
/// `--space-5` at the sides, no fill; focused, a line of the accent under it.
fn search_box(app: &App, cx: &Cx, k: &Tokens, shown: usize) -> V {
    let field = text_field(INPUT)
        .role(Role::ComboBox)
        .label("Search commands, bots and conversations")
        .expanded(shown > 0)
        .value(&app.palette.query)
        .placeholder("Find a command, bot or conversation")
        .max_len(200)
        .on_change(|app: &mut App, _, new| typed(app, new))
        .on_submit(|app: &mut App, act| pick_chosen(app, act))
        .on_key_with(|app: &mut App, act, ev| {
            let m = ev.mods;
            if m.alt || m.cmd || m.ctrl || m.shift {
                return false;
            }
            match ev.key.as_str() {
                "ArrowDown" => step(app, act, 1),
                "ArrowUp" => step(app, act, -1),
                _ => return false,
            }
            true
        })
        .h(INPUT_H)
        .w_full()
        .pad_xy(SPACE_5, SPACE_4)
        .font_size(SIZE_TITLE)
        .line_height(LEADING)
        .color(k.fg)
        // `outline: none`: the box's own mark is the line under it.
        .focus_ring(weft::Color::TRANSPARENT);
    let mut wrap = col().key("palette-box").shrink(0.0).child(field);
    if cx.is_focused(INPUT) {
        // `inset 0 -2px 0 accent`: the hole moves up by the line's width.
        wrap = wrap.shadow(Shadow::inset(0.0, -2.0, 0.0, 0.0, k.accent));
    }
    wrap
}

/// `[role=group] > small`: a group's name.
fn group_name(name: &str, k: &Tokens) -> V {
    words(name, SIZE_SMALL, LEADING, k.fg_muted)
        .weight(WEIGHT_STRONG)
        .pad_edges(weft::Edges {
            top: SPACE_2,
            right: SPACE_2,
            bottom: SPACE_1,
            left: SPACE_2,
        })
}

/// `.palette .row`: a line, with the bot's face, the name (and what is under it) and the key that
/// does the same at its end. The chosen one has the current fill.
fn option(c: &Choice, i: usize, chosen: bool, k: &Tokens) -> V {
    let tall = c.hint.is_some() || c.bot.is_some();
    let mut label = col().shrink(1.0).min_w(0.0).child(
        text(&c.label)
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
    );
    if let Some(hint) = &c.hint {
        label = label.child(
            text(hint)
                .max_lines(1)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    let mut r = row()
        .key(option_key(i))
        .role(Role::Option)
        .selected(chosen)
        .label(&c.label)
        .w_full()
        .min_h(if tall { ROW_H } else { CONTROL_H })
        .shrink(0.0)
        .pad_xy(SPACE_2, SPACE_1)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(if chosen {
            k.bg_current
        } else {
            weft::Color::TRANSPARENT
        })
        .hover_fill(if chosen { k.bg_current } else { k.bg_hover })
        .cursor(Cursor::Pointer)
        .align(Align::Center)
        .on_hover(move |app: &mut App, over| {
            if over {
                app.palette.at = i;
            }
        })
        .on_press_with(move |app: &mut App, act| pick(app, act, i));
    if let Some(bot) = &c.bot {
        r = r.child(avatar(bot, AVATAR, k));
    }
    r = r.child(label);
    if let Some(keys) = c.keys {
        r = r.child(el().grow(1.0)).child(
            row()
                .key(format!("palette-{i}-keys"))
                .shrink(0.0)
                .pad_xy(SPACE_1, 0.0)
                .radius(RADIUS_S)
                .fill(k.bg_hover)
                .child(mono(keys, SIZE_SMALL, LEADING, k.fg_muted)),
        );
    }
    r
}

/// `.empty`: nothing matches, and a button that empties the box.
fn nothing(app: &App, k: &Tokens) -> V {
    col()
        .key("palette-empty")
        .shrink(0.0)
        .align(Align::Center)
        .pad_xy(SPACE_4, SPACE_5)
        .child(
            words(
                format!("Nothing matches “{}”.", app.palette.query.trim()),
                SIZE_UI,
                LEADING,
                k.fg_muted,
            )
            .pad_xy(0.0, SPACE_2),
        )
        .child(
            forms::action(k, CLEAR, "Clear the search", Kind::Fill, true, true).on_press_with(
                |app: &mut App, act| {
                    typed(app, "");
                    act.focus(INPUT);
                },
            ),
        )
}
