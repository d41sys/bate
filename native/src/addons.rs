//! Add-ons: what a bot can be given, for every bot and project at once. Its title is its menu
//! (`pages`): the pages (Connectors, Skills, Workplaces) are what it lists.
//!
//! This file also holds what the three pages share: who made an add-on and how it says so, one
//! add-on and the bots that have it (`placed`), the lines of a list (`.rows li`, `.what`, a
//! summary that opens), and the one sheet's state (`sheet`).

use crate::app::App;
use crate::controls::{Tip, mono, words};
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::pages;
use crate::resource::Resource;
use crate::sheet;
use crate::tokens::*;
use crate::{connectors, skills, workplaces};
use serde_json::{Value, json};
use weft::{Align, Cx, El, Role, col, el, row, wrap_row};

type V = El<App>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Connectors,
    Skills,
    Workplaces,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Connectors, Tab::Skills, Tab::Workplaces];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Connectors => "Connectors",
            Tab::Skills => "Skills",
            Tab::Workplaces => "Workplaces",
        }
    }
}

#[derive(Debug, Default)]
pub struct Page {
    pub tab: Tab,
    /// The sheet that is open over the page, if one is.
    pub sheet: Option<sheet::Open>,
    /// The bots the lists of the page shown are asked for.
    watched: Vec<String>,
    /// The number of the last request a sheet made: each has a key of its own.
    pub serial: u64,
}

/// What the page shown asks for (keys start `addons:`).
fn watch(app: &mut App) -> Vec<String> {
    match app.addons.tab {
        Tab::Connectors => connectors::enter(app),
        Tab::Skills => skills::enter(app),
        Tab::Workplaces => workplaces::enter(app),
    }
}

pub fn enter(app: &mut App) -> Vec<String> {
    app.addons = Page::default();
    app.connectors = connectors::Page::default();
    app.skills = skills::Page::default();
    app.workplaces = workplaces::Page::default();
    watch(app)
}

/// The person goes to another page of Add-ons.
pub fn show(app: &mut App, tab: Tab) {
    if app.addons.tab == tab {
        return;
    }
    app.state.unwatch("addons:");
    app.forms.forget_prefix("addons:");
    app.addons = Page {
        tab,
        ..Page::default()
    };
    app.connectors = connectors::Page::default();
    app.skills = skills::Page::default();
    app.workplaces = workplaces::Page::default();
    let lines = watch(app);
    app.send_all(lines);
}

/// What is to be done after the service has said something: the lists follow the bots, a sheet
/// goes on to its next step, a look that came opens its sheet, and the catalog is read again when
/// what it says about what is installed went stale. Called once the window has taken in its lines.
pub fn after_lines(app: &mut App) {
    if app.screen != crate::app::Screen::Addons {
        return;
    }
    follow_bots(app);
    sheet::advance(app);
    skills::opened(app);
    workplaces::opened(app);
    workplaces::refresh_catalog(app);
}

/// Asks for the lists of every bot there is now, again when the bots change.
fn follow_bots(app: &mut App) {
    let tab = app.addons.tab;
    let bots: Vec<String> = app.state.bots.iter().map(|b| b.id.clone()).collect();
    if tab == Tab::Workplaces || app.addons.watched == bots {
        return;
    }
    app.state.unwatch("addons:list:");
    let lines = match tab {
        Tab::Connectors => connectors::enter(app),
        _ => skills::enter(app),
    };
    app.send_all(lines);
}

/// The lists of every bot, asked for and kept up to date: `kind` is `connectors` or `skills`.
pub fn watch_lists(
    app: &mut App,
    kind: &str,
    command: &'static str,
    events: &'static [&'static str],
) {
    let bots: Vec<String> = app.state.bots.iter().map(|b| b.id.clone()).collect();
    for id in &bots {
        app.watch(Resource::new(
            list_key(kind, id),
            command,
            json!({"bot": id}),
            events,
        ));
    }
    app.addons.watched = bots;
}

/// Where the list of `kind` of `bot` is kept.
pub fn list_key(kind: &str, bot: &str) -> String {
    format!("addons:list:{kind}:{bot}")
}

/// What each bot has of one kind (`list_skills`, `list_connectors`): the items of those that
/// answered, whether any has not, and the first failure.
pub struct Lists {
    pub lists: Vec<(String, Vec<Value>)>,
    pub loading: bool,
    pub error: Option<String>,
}

pub fn lists(app: &App, kind: &str, field: &str) -> Lists {
    let pages = &app.state.pages;
    let mut out = Lists {
        lists: Vec::new(),
        loading: false,
        error: None,
    };
    for bot in &app.state.bots {
        let key = list_key(kind, &bot.id);
        match pages.get(&key) {
            Some(value) => out.lists.push((
                bot.id.clone(),
                value[field].as_array().cloned().unwrap_or_default(),
            )),
            None => match pages.error(&key) {
                Some(why) => {
                    out.error.get_or_insert_with(|| why.to_owned());
                }
                None => out.loading = true,
            },
        }
    }
    out
}

/// The name of a bot, or its id when it is not listed.
pub fn bot_name(app: &App, id: &str) -> String {
    app.state
        .bots
        .iter()
        .find(|b| b.id == id)
        .map_or_else(|| id.to_owned(), |b| b.name.clone())
}

/// The names of some bots, one after the other.
pub fn bot_names(app: &App, ids: &[String]) -> String {
    ids.iter()
        .map(|id| bot_name(app, id))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---- Who made it ----

/// Who made an add-on, as far as Bate can say, shown before it is installed.
pub mod made_by {
    pub const CATALOG: &str = "Bate's catalog, a list in Bate's own repository on GitHub (d41sys/bate). Each entry pins the exact archive by its hash.";
    pub const FOLDER: &str = "A folder you chose on this Mac. Bate cannot tell who made it.";
    pub const TYPED: &str = "You, here. Bate cannot tell who runs the server or the program.";
    pub const CONNECTOR_LIST: &str = "Bate's list of connectors, a file in Bate's own repository on GitHub (d41sys/bate). An entry is a pointer, not a recommendation: Bate has not checked the server or the program it names.";
    pub const SKILL_LIST: &str = "Bate's list of skills, a file in Bate's own repository on GitHub (d41sys/bate). Each entry pins the exact archive by its hash, but is not a recommendation: Bate has not checked what the skill says.";

    pub fn copy(bot: &str) -> String {
        format!("{bot}'s copy. Bate cannot tell who made it.")
    }
}

/// Who the file of an add-on says made it: shown as the claim it is, never as a fact.
pub fn by_line(author: &str) -> String {
    format!("By {author} (not checked)")
}

/// One add-on and the bots that have it, each with its own copy's data.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed<T> {
    pub name: String,
    pub users: Vec<(String, T)>,
}

/// Groups what each bot has by `same` (the name, unless the bots' copies must also match), sorted
/// by name.
pub fn placed<T: Clone>(
    lists: &[(String, Vec<T>)],
    name: impl Fn(&T) -> String,
    same: impl Fn(&T) -> String,
) -> Vec<Placed<T>> {
    let mut rows: Vec<(String, Placed<T>)> = Vec::new();
    for (bot, items) in lists {
        for item in items {
            let key = same(item);
            let at = match rows.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    rows.push((
                        key,
                        Placed {
                            name: name(item),
                            users: Vec::new(),
                        },
                    ));
                    rows.len() - 1
                }
            };
            rows[at].1.users.push((bot.clone(), item.clone()));
        }
    }
    rows.sort_by(|(a, x), (b, y)| {
        x.name
            .to_lowercase()
            .cmp(&y.name.to_lowercase())
            .then_with(|| x.name.cmp(&y.name))
            .then_with(|| a.cmp(b))
    });
    rows.into_iter().map(|(_, row)| row).collect()
}

/// The one line of a row: on for how many of the bots that have it.
pub fn on_for(on: usize, copies: usize, bots: usize) -> String {
    let plural = if copies == 1 { "bot" } else { "bots" };
    let some = if copies < bots { " that have it" } else { "" };
    format!("On for {on} of {copies} {plural}{some}")
}

/// Every word of `query` is in one of the texts, in any case; no query matches all.
pub fn matches(query: &str, texts: &[&str]) -> bool {
    let hay = texts.join("\n").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| hay.contains(word))
}

/// A size for the person: `1.5 GiB`, `300 MiB`, `12 KiB`, `5 B`.
pub fn size_text(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB"];
    let mut n = bytes as f64;
    let mut i = 0;
    while n >= 1024.0 && i < units.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{n:.1} {}", units[i])
    }
}

/// The words of an add-on's name for a plural: `1 tool`, `2 tools`.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---- The look of a page of lists ----

/// Blocks one under another with the margins of the page's rules: between two the larger of the
/// first's bottom and the next's top (margins collapse), and the first's top and the last's
/// bottom stay.
#[derive(Default)]
pub struct Flow {
    blocks: Vec<(f32, f32, V)>,
}

impl Flow {
    pub fn new() -> Flow {
        Flow::default()
    }

    /// A block with `top` and `bottom` margins.
    pub fn push(&mut self, top: f32, bottom: f32, block: V) {
        self.blocks.push((top, bottom, block));
    }

    /// `p`: margins of `--space-2`.
    pub fn p(&mut self, block: V) {
        self.push(SPACE_2, SPACE_2, block);
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn col(self) -> V {
        let mut out = col();
        let mut before = 0.0_f32;
        for (top, bottom, block) in self.blocks {
            out = out.child(el().h(before.max(top)).shrink(0.0)).child(block);
            before = bottom;
        }
        out.child(el().h(before).shrink(0.0))
    }
}

/// `.head`: a section's heading with its small buttons at the end (margin `--space-5` over it,
/// `--space-2` under).
pub fn head(flow: &mut Flow, k: &Tokens, title: &str, buttons: Vec<V>) {
    let actions = (!buttons.is_empty()).then(|| {
        row()
            .gap(SPACE_2)
            .align(Align::Center)
            .shrink(0.0)
            .children(buttons)
    });
    flow.push(SPACE_5, SPACE_2, forms::head(k, title, actions));
}

/// `.note`: a paragraph in the quiet colour.
pub fn note(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg_muted)
}

/// `.error` as a paragraph, for a reader of the screen too.
pub fn error_line(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.danger).role(Role::Alert)
}

/// `.rows`: the tiles of a list, `--space-1` apart.
pub fn rows(items: Vec<V>) -> V {
    col().gap(SPACE_1).children(items)
}

/// `.rows li`: a tile of its own. `line` is its first line (what it is, its buttons); what
/// follows (a summary that opens, a note) is each on a line of its own `--space-3` under.
pub fn tile(k: &Tokens, key: String, line: V, more: Vec<V>) -> V {
    col()
        .key(key)
        .min_h(ROW_H_L)
        .pad_xy(SPACE_4, SPACE_2)
        .gap(SPACE_3)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .justify(weft::Justify::Center)
        .child(line)
        .children(more)
}

/// `.rows li > .what` and `.rows li > .actions`: a line of a tile.
pub fn tile_line(what: V, actions: Vec<V>) -> V {
    let mut line = row().gap(SPACE_3).align(Align::Center).child(what);
    if !actions.is_empty() {
        line = line.child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .shrink(0.0)
                .children(actions),
        );
    }
    line
}

/// `.what`: a name in bold and a small line for each fact.
pub fn what(k: &Tokens, name: &str, lines: Vec<V>) -> V {
    let mut all = vec![
        words(name, SIZE_UI, LEADING, k.fg)
            .weight(WEIGHT_STRONG)
            .role(Role::Heading),
    ];
    all.extend(lines);
    what_of(all)
}

/// `.what` of lines that are all given.
pub fn what_of(lines: Vec<V>) -> V {
    col().w(0.0).grow(1.0).children(lines)
}

/// `label:has(> input[role=switch])` with words of its own: a switch that takes effect at once
/// and says what it is for to a screen reader (`label`) apart from the words beside it.
pub fn switch(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    shown: &str,
    on: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    let knob = el()
        .size(SWITCH_H - SPACE_1, SWITCH_H - SPACE_1)
        .radius(RADIUS_PILL)
        .fill(if on { k.on_ink } else { k.bg });
    let track = row()
        .size(SWITCH_W, SWITCH_H)
        .shrink(0.0)
        .pad(SPACE_0)
        .align(Align::Center)
        .justify(if on {
            weft::Justify::End
        } else {
            weft::Justify::Start
        })
        .radius(RADIUS_PILL)
        .fill(if on { k.ink } else { k.border_field })
        .child(knob);
    crate::controls::button(k, key.into(), label, false)
        .role(Role::Switch)
        .checked(on)
        .h(LEADING)
        .gap(SPACE_2)
        .on_press(toggle)
        .child(track)
        .child(words(shown, SIZE_UI, LEADING, k.fg))
}

/// `label:has(> input[role=switch])` of one bot or project: forms' switch, as high as its words (a
/// label is one line of the page's text, not a control).
pub fn bot_switch(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    on: bool,
    enabled: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    forms::switch(k, key, label, on, enabled, toggle).h(LEADING)
}

/// A small button on a tile (`--fill` one step up from the page): `label` is what a screen reader
/// reads, `shown` what is drawn.
pub fn button(k: &Tokens, key: impl Into<String>, label: &str, shown: &str) -> V {
    forms::action(k, key, shown, forms::Kind::Fill, true, true).label(label)
}

/// `RowMenu`: the `⋯` at the end of a row (a round button, quiet until pointed at) and, while it is
/// open, the menu of the row's other actions. `key` names the row; its keys are `<key>-more` for
/// the button and `<key>-menu` (items `<key>-menu:0`, …) for the menu. `name` is what a screen
/// reader reads after "More actions".
pub fn row_menu(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    key: &str,
    name: &str,
    items: Vec<weft::MenuItem<App>>,
) -> V {
    let more = format!("{key}-more");
    let open = app.forms.is_open(&more);
    let toggle = more.clone();
    let trigger = crate::controls::button(k, more.clone(), &format!("More actions: {name}"), false)
        .size(CONTROL_H, CONTROL_H)
        .radius(RADIUS_PILL)
        .center()
        .hover_fill(k.bg_hover)
        .expanded(open)
        .tip("More actions")
        .on_press(move |app: &mut App| app.forms.toggle(&toggle))
        .child(sign(Glyph::Ellipsis, ICON, k.fg_muted));
    let mut out = row().align(Align::Center).child(trigger);
    if open {
        let shut = more.clone();
        out = out.child(weft::menu(
            cx,
            format!("{key}-menu"),
            more,
            items,
            move |app: &mut App| app.forms.set_open(&shut, false),
        ));
    }
    out
}

/// `.what > small`.
pub fn small(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// `.what > small` that is an error.
pub fn small_error(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.danger).role(Role::Alert)
}

/// `<small><code>…</code></small>`: an address or a program in the mono font on the tile's fill.
pub fn small_code(k: &Tokens, s: &str) -> V {
    row().child(
        row()
            .pad_xy(SPACE_1, 0.0)
            .radius(RADIUS_S)
            .fill(k.bg_soft_2)
            .child(mono(s, SIZE_SMALL, LEADING_SMALL, k.fg).selectable()),
    )
}

/// `<details><summary>`: a line of small quiet words with the drawn arrow before it, turned
/// down while it is open. `key` is the line's key; what is open is kept in `app.forms`.
pub fn details(
    app: &App,
    k: &Tokens,
    key: &str,
    summary: Vec<V>,
    inside: impl FnOnce() -> Vec<V>,
) -> V {
    let open = app.forms.is_open(key);
    let toggle = key.to_owned();
    let mut line = wrap_row().align(Align::Center);
    for part in summary {
        line = line.child(part);
    }
    let head = crate::controls::button(k, key.to_owned(), "", false)
        .label(if open { "Fold" } else { "Open" })
        .gap(SPACE_1)
        .on_press(move |app: &mut App| app.forms.toggle(&toggle))
        .child(
            sign(
                if open {
                    Glyph::ChevronDown
                } else {
                    Glyph::ChevronRight
                },
                SIZE_SMALL,
                k.fg_muted,
            )
            .shrink(0.0),
        )
        .child(line);
    let mut c = col().child(head);
    if open {
        c = c.children(inside());
    }
    c
}

/// The text of a summary: small, quiet.
pub fn summary_text(k: &Tokens, s: &str) -> V {
    inline(k, s)
}

/// `<small>` outside `.what`: small, and the line height of the page, not `leading-small`.
pub fn inline(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING, k.fg_muted)
}

/// `<small class="error">` outside `.what`.
pub fn inline_error(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING, k.danger).role(Role::Alert)
}

/// `.rows li > details .rows li`: a line of what is inside a tile, with no fill of its own, at
/// least a control high.
pub fn inner_line(parts: Vec<V>) -> V {
    wrap_row()
        .min_h(CONTROL_H)
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_3)
        .line_gap(SPACE_3)
        .align(Align::Center)
        .children(parts)
}

/// `.rows` inside a tile (under a summary that is open): `--space-2` over and under it.
pub fn inner_rows(items: Vec<V>) -> V {
    rows(items).pad_xy(0.0, SPACE_2)
}

/// `main > section` under the page's header: the page's own padding is `0 --space-5 --space-5`, so
/// the first heading's margin is all there is over it.
pub(crate) fn page_body(key: &str, max_w: f32, content: V) -> V {
    col()
        .key(key.to_owned())
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .pad_edges(weft::Edges {
            top: 0.0,
            right: SPACE_5,
            bottom: SPACE_5,
            left: SPACE_5,
        })
        .child(col().w_full().max_w(max_w).child(content))
}

/// `.find`: a search box that takes the line.
pub fn find(app: &App, k: &Tokens, key: &str, label: &str, placeholder: &str) -> V {
    row()
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            forms::field(app, k, key, label, "")
                .placeholder(placeholder)
                .w(0.0)
                .grow(1.0),
        )
}

pub fn screen(app: &App, cx: &Cx, k: &Tokens) -> V {
    let tab = app.addons.tab;
    let body = match tab {
        Tab::Connectors => connectors::body(app, cx, k),
        Tab::Skills => skills::body(app, cx, k),
        Tab::Workplaces => workplaces::body(app, cx, k),
    };
    weft::col()
        .grow(1.0)
        .h(0.0)
        .child(
            pages::header(true).child(row().w(0.0).grow(1.0).align(Align::Center).child(
                pages::title(
                    k,
                    "Add-ons",
                    None,
                    (tab != Tab::Connectors).then(|| tab.name()),
                ),
            )),
        )
        .child(page_body("addons-page-body", THREAD_W, body))
        .children(sheet::view(app, cx, k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_add_on_and_its_bots_are_one_row_sorted_by_name() {
        let lists = vec![
            ("b1".to_owned(), vec!["pears", "Apples"]),
            ("b2".to_owned(), vec!["apples", "pears"]),
        ];
        let rows = placed(&lists, |s| s.to_string(), |s| s.to_lowercase());
        let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Apples", "pears"]);
        assert_eq!(rows[0].users.len(), 2);
        // Copies that differ are rows of their own.
        let rows = placed(&lists, |s| s.to_string(), |s| s.to_string());
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn a_row_says_how_many_of_the_bots_that_have_it_have_it_on() {
        assert_eq!(on_for(1, 2, 2), "On for 1 of 2 bots");
        assert_eq!(on_for(1, 1, 3), "On for 1 of 1 bot that have it");
        assert_eq!(on_for(2, 2, 6), "On for 2 of 2 bots that have it");
    }

    #[test]
    fn a_search_needs_every_word_in_any_case() {
        assert!(matches("", &["x"]));
        assert!(matches(
            "FROST read",
            &["frost-watch", "Reads the frost forecast"]
        ));
        assert!(!matches(
            "frost jam",
            &["frost-watch", "Reads the frost forecast"]
        ));
    }

    #[test]
    fn sizes_are_said_in_the_largest_unit_that_fits() {
        assert_eq!(size_text(5), "5 B");
        assert_eq!(size_text(12 * 1024), "12.0 KiB");
        assert_eq!(size_text(1_572_864), "1.5 MiB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }
}
