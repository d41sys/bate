//! What the screens of settings and add-ons are made of: `.group`, `.setting`, the switch, the
//! text field, the select, a note, an error, a code with its Copy. Each is the rule of
//! `style.css` for that class, in tokens; a screen is these and its own words.
//!
//! The page has a select where a setting is one of a few things: weft's `select`, which opens its
//! list against itself (whether it is open is kept by key in [`Forms`], with the text typed into
//! a field until it is saved, so a screen holds no state of its own for either).

use crate::app::App;
use crate::controls::{self, kit_cx, mono, words};
use crate::tokens::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use weft::{Act, Align, Color, Cx, El, Role, col, row, text_area, text_field, wrap_row};
use weft_kit::{InputShell, InputSize, Select, Switch, SwitchSize};

type V = El<App>;

/// What is typed into fields and what is opened, by key, for as long as the screen is shown.
#[derive(Debug, Default)]
pub struct Forms {
    typed: HashMap<String, String>,
    open: HashSet<String>,
    /// The fields a request was made of, and whether the person wrote on in them since.
    sent: HashMap<String, bool>,
}

impl Forms {
    /// What the person typed under `key`, if they have.
    pub fn typed(&self, key: &str) -> Option<&str> {
        self.typed.get(key).map(String::as_str)
    }

    /// What the field under `key` shows: what was typed, else `saved`, the value the service has.
    pub fn value<'a>(&'a self, key: &str, saved: &'a str) -> &'a str {
        self.typed(key).unwrap_or(saved)
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.typed.insert(key.to_owned(), value.to_owned());
        self.touch(key);
    }

    /// What is in the fields is on its way to the service. The person may write on until the
    /// answer comes, and that is not to be taken for what was sent.
    pub fn send(&mut self, keys: &[&str]) {
        for key in keys {
            self.sent.insert((*key).to_owned(), false);
        }
    }

    /// The person wrote in the field; for a secret, whose words are not kept here.
    pub fn touch(&mut self, key: &str) {
        if let Some(since) = self.sent.get_mut(key) {
            *since = true;
        }
    }

    /// Whether the field still holds what was sent of it.
    pub fn as_sent(&self, key: &str) -> bool {
        self.sent.get(key) == Some(&false)
    }

    /// What was sent of the field was taken: it is empty again, unless the person wrote on.
    pub fn took(&mut self, key: &str) {
        if self.as_sent(key) {
            self.forget(key);
        }
    }

    /// What the service has for the field changed: the text gives way to it, unless the person
    /// wrote on while that change was on its way.
    pub fn give_way(&mut self, key: &str) {
        if self.sent.remove(key) != Some(true) {
            self.typed.remove(key);
        }
    }

    /// The field is shown as the service has it again (it was saved, or the edit was dropped).
    pub fn forget(&mut self, key: &str) {
        self.typed.remove(key);
        self.sent.remove(key);
    }

    /// Everything of a screen that is left.
    pub fn forget_prefix(&mut self, prefix: &str) {
        self.typed.retain(|k, _| !k.starts_with(prefix));
        self.open.retain(|k| !k.starts_with(prefix));
        self.sent.retain(|k, _| !k.starts_with(prefix));
    }

    pub fn is_open(&self, key: &str) -> bool {
        self.open.contains(key)
    }

    pub fn set_open(&mut self, key: &str, open: bool) {
        if open {
            self.open.insert(key.to_owned());
        } else {
            self.open.remove(key);
        }
    }

    pub fn toggle(&mut self, key: &str) {
        let open = self.is_open(key);
        self.set_open(key, !open);
    }
}

pub use crate::controls::{Kind, action};

/// The heading of a section: one look on every page.
pub fn heading(k: &Tokens, title: &str) -> V {
    words(title, SIZE_UI, LEADING, k.fg)
        .weight(WEIGHT_STRONG)
        .role(Role::Heading)
}

/// A group of settings: its heading, then its rows on one card. Groups follow each other a `--space-5` apart (`stack`).
pub fn group(k: &Tokens, id: &str, title: &str, rows: Vec<V>) -> V {
    section(k, id, title, plain_card(k, rows))
}

/// [`group`] with no heading, where the page's title says what it is.
pub fn card(k: &Tokens, id: &str, rows: Vec<V>) -> V {
    plain_card(k, rows).key(format!("group-{id}"))
}

fn plain_card(k: &Tokens, rows: Vec<V>) -> V {
    col()
        .pad_xy(SPACE_4, SPACE_2)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .children(rows)
}

/// [`group`] for what already stands apart, such as tiles: the heading and no card round them.
pub fn section(k: &Tokens, id: &str, title: &str, content: V) -> V {
    under(id, heading(k, title), content)
}

/// `section`, with how many things are in it said after the heading.
pub fn counted_section(k: &Tokens, id: &str, title: &str, count: usize, content: V) -> V {
    let head = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(heading(k, title))
        .child(words(
            count.to_string(),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    under(id, head, content)
}

fn under(id: &str, head: V, content: V) -> V {
    col()
        .key(format!("group-{id}"))
        .gap(SPACE_2)
        .child(head)
        .child(content)
}

/// Groups, headings and the like one under another, `--space-5` apart.
pub fn stack(children: Vec<V>) -> V {
    col().gap(SPACE_5).children(children)
}

/// `.head`: a section's heading with its one action at the end.
pub fn head(k: &Tokens, title: &str, action: Option<V>) -> V {
    let mut r = row()
        .align(Align::Center)
        .gap(SPACE_3)
        .child(heading(k, title).grow(1.0).w(0.0));
    if let Some(action) = action {
        r = r.child(action);
    }
    r
}

/// The least width of a row's name with `hint` bytes of small words under it. A paragraph keeps the
/// measure of one: a wide control goes under it before it is a column of a few words a line.
pub(crate) fn name_min_w(hint: usize) -> f32 {
    if hint > 120 {
        NAME_MIN_W + SPACE_5 * 4.0
    } else {
        NAME_MIN_W
    }
}

/// `.setting`: its name and one small line at the start, its control at the end. A control wide
/// as a text field has the rest of the row (`wide`: under the name).
pub fn setting(k: &Tokens, what: &str, hint: Option<&str>, control: V) -> V {
    let least = name_min_w(hint.map_or(0, str::len));
    let name = setting_name(k, what, hint).w(0.0).grow(1.0).min_w(least);
    // In a narrow window the control goes under the name rather than crush it.
    beside(name, least, control)
}

/// A name with the words that go with it under it, as every card and row has them.
pub(crate) fn named(name: V, under: Vec<V>) -> V {
    let under = (!under.is_empty()).then(|| col().children(under));
    col().gap(NAME_GAP).child(name).children(under)
}

fn setting_name(k: &Tokens, what: &str, hint: Option<&str>) -> V {
    let hint = hint.map(|hint| words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    named(
        words(what, SIZE_UI, LEADING, k.fg),
        hint.into_iter().collect(),
    )
}

/// `.setting`: a row's name, and its control at the end. Both start at the row's top, which with
/// the card's room is as far from the card's top as they are from its sides; a name lower than
/// the control is centred beside it.
pub(crate) fn beside(name: V, min_w: f32, control: V) -> V {
    let name = row()
        .w(0.0)
        .grow(1.0)
        .min_w(min_w)
        .align(Align::Center)
        .child(name);
    wrap_row()
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_4)
        .line_gap(SPACE_2)
        .align(Align::Stretch)
        .child(name)
        .child(
            col()
                .shrink(0.0)
                .child(row().gap(SPACE_2).align(Align::Center).child(control)),
        )
}

/// `.setting.wide`: the name and its line, and under them the control as wide as the column.
pub fn setting_wide(k: &Tokens, what: &str, hint: Option<&str>, control: V) -> V {
    col()
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_2)
        .child(setting_name(k, what, hint))
        .child(control)
}

/// A line of the group's own words (`.group-rows > p`).
pub fn paragraph(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg).pad_xy(0.0, SPACE_2)
}

/// `.note`, at the size of a group's small lines.
pub fn note(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted).pad_xy(0.0, SPACE_2)
}

/// `.error`: why something did not go, in the colour of danger.
pub fn error(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.danger).role(Role::Alert)
}

/// `.saved`: "✓ Saved", by the control that was saved; nothing before.
pub fn saved(app: &App, k: &Tokens, key: &str) -> Option<V> {
    app.state
        .pages
        .saves
        .saved(key)
        .then(|| words("✓ Saved", SIZE_SMALL, LEADING, k.fg_muted))
}

/// Why the change under `key` did not go, if it did not.
pub fn failure(app: &App, k: &Tokens, key: &str) -> Option<V> {
    app.state
        .pages
        .saves
        .error(key)
        .map(|message| error(k, message).pad_xy(0.0, SPACE_1))
}

/// "Loading…" until the service has answered, else its failure; none once there is a reply to show.
pub fn loading(app: &App, k: &Tokens, key: &str) -> Option<V> {
    let pages = &app.state.pages;
    if let Some(message) = pages.error(key)
        && pages.get(key).is_none()
    {
        return Some(error(k, message));
    }
    pages
        .loading(key)
        .then(|| words("Loading…", SIZE_UI, LEADING, k.fg_muted))
}

/// A switch that takes effect at once (`input[role=switch]`), built on [`weft_kit::Switch`]
/// (`SwitchSize::Small` = 28×16 with spring-gliding thumb).
pub fn switch(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    on: bool,
    enabled: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    let toggle = Rc::new(toggle);
    kit_cx(k.scheme, |cx| {
        Switch::new(key.into(), label)
            .size(SwitchSize::Small)
            .on(on)
            .disabled(!enabled)
            .on_change(move |app: &mut App, _, _| toggle(app))
            .build(cx)
    })
    .h(CONTROL_H_SMALL)
}

/// A switch with no words: its label is for the reader of the screen, not drawn.
pub fn bare_switch(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    on: bool,
    enabled: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    let toggle = Rc::new(toggle);
    kit_cx(k.scheme, |cx| {
        Switch::new(key.into(), label)
            .size(SwitchSize::Small)
            .on(on)
            .disabled(!enabled)
            .hide_label()
            .on_change(move |app: &mut App, _, _| toggle(app))
            .build(cx)
    })
    .size(SWITCH_W, SWITCH_H)
}

/// How far the words of a field and of a select stand in from its edge.
const FIELD_PAD: f32 = SPACE_3;

/// A text field or a text area before its frame: what a caller sets on the field itself, then
/// [`Field::build`] puts the kit's input shell round it. The field keeps its key, which is what
/// takes the focus; the shell is keyed `<key>:box`.
pub struct Field {
    key: String,
    field: V,
    area: bool,
    search: bool,
}

impl Field {
    /// Plain words on the page's own field look, in no form.
    fn new(key: &str, field: V, area: bool, k: &Tokens) -> Field {
        Field {
            key: key.to_owned(),
            field: field
                .grow(1.0)
                .min_w(0.0)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg)
                .focus_ring(Color::TRANSPARENT),
            area,
            search: false,
        }
    }

    pub fn placeholder(mut self, words: &str) -> Field {
        self.field = self.field.placeholder(words);
        self
    }

    /// It looks for something in a list: it has no line while it is written in.
    pub fn search(mut self) -> Field {
        self.search = true;
        self
    }

    pub fn max_len(mut self, max: usize) -> Field {
        self.field = self.field.max_len(max);
        self
    }

    /// The words the field shows, where they are not what is typed or saved under its key.
    pub fn value(mut self, words: &str) -> Field {
        self.field = self.field.value(words);
        self
    }

    pub fn disabled(mut self, on: bool) -> Field {
        self.field = self.field.disabled(on);
        self
    }

    pub fn masked(mut self, on: bool) -> Field {
        self.field = self.field.masked(on);
        self
    }

    pub fn on_change(mut self, run: impl Fn(&mut App, &mut Act, &str) + 'static) -> Field {
        self.field = self.field.on_change(run);
        self
    }

    pub fn on_submit(mut self, run: impl Fn(&mut App, &mut Act) + 'static) -> Field {
        self.field = self.field.on_submit(run);
        self
    }

    /// The field in its frame, as wide as what holds it: a fill, one step stronger while it is
    /// written in.
    pub fn build(self, cx: &Cx) -> V {
        let frame = format!("{}:box", self.key);
        let k = Tokens::of(cx.scheme());
        let fill = if !self.search && cx.focus_within(&frame) {
            k.field_active()
        } else {
            k.bg_field
        };
        let pad = FIELD_PAD - 1.0 - weft::FIELD_TEXT_INSET;
        let shell = InputShell::new()
            .key(frame)
            .size(InputSize::Small)
            // The words are `FIELD_PAD` in from the frame's edge: the line's one px and the engine's
            // own room round what is typed are in it.
            .pad_x(pad, pad)
            .multiline(self.area);
        // The kit is not told of the focus: it would put a line round the field.
        let shell = kit_cx(cx.scheme(), |kit| {
            // 8 above and below the words of an area, the kit's one px of line in it.
            if self.area {
                shell.pad_y(SPACE_2 - 1.0).child(self.field).build(kit)
            } else {
                shell.child(self.field.h_full()).build(kit).h(FIELD_H)
            }
        });
        shell.w_full().fill(fill).border(1.0, Color::TRANSPARENT)
    }
}

/// Overwrites the allocated bytes of `s` with NUL bytes and clears it so sensitive input
/// never lingers in UI state after submit, cancel, or leaving a screen.
pub fn wipe_string(s: &mut String) {
    let cap = s.capacity();
    if cap > 0 {
        s.clear();
        for _ in 0..cap {
            s.push('\0');
        }
    }
    s.clear();
}

/// A masked one-line secret field whose value lives in a dedicated caller-owned buffer rather than
/// `App::forms`.
pub fn secret_field(
    k: &Tokens,
    key: &str,
    label: &str,
    value: &str,
    on_change: impl Fn(&mut App, &mut weft::Act, &str) + 'static,
) -> Field {
    let field = text_field(key.to_owned())
        .label(label)
        .value(value)
        .masked(true)
        .on_change(on_change);
    Field::new(key, field, false, k)
}

/// `input`: one line, `--control-h` high. It shows what is typed under `key`, else `saved`; the
/// caller sets the width, the placeholder and what Enter does.
pub fn field(app: &App, k: &Tokens, key: &str, label: &str, saved: &str) -> Field {
    let typed = key.to_owned();
    let field = text_field(key.to_owned())
        .label(label)
        .value(app.forms.value(key, saved))
        .on_change(move |app: &mut App, _, new| {
            app.state.pages.saves.edit(&typed);
            app.forms.set(&typed, new)
        });
    Field::new(key, field, false, k)
}

/// `input type=number`: digits only.
pub fn number(app: &App, k: &Tokens, key: &str, label: &str, saved: &str) -> Field {
    let typed = key.to_owned();
    let field = text_field(key.to_owned())
        .label(label)
        .value(app.forms.value(key, saved))
        .on_change(move |app: &mut App, _, new| {
            app.state.pages.saves.edit(&typed);
            set_digits(app, &typed, new)
        });
    Field::new(key, field, false, k)
}

/// The digits of `new` are kept under `key`. A number of more than nine is not taken at all: cut
/// short it would be another number.
pub fn set_digits(app: &mut App, key: &str, new: &str) {
    let digits: String = new.chars().filter(char::is_ascii_digit).collect();
    if digits.len() <= 9 {
        app.forms.set(key, &digits);
    }
}

/// `textarea`: `rows` lines are shown, as `rows` of the page's element does, and it scrolls past
/// them. It has the handle of `resize: vertical` (`textarea` in `style.css`): dragged, it is as
/// short as a control (`min-height: var(--control-h)`) and as tall as `RESIZE_MAX_H`.
pub fn area(app: &App, k: &Tokens, key: &str, label: &str, saved: &str, rows: u32) -> Field {
    area_under(app, k, key, key, label, saved, rows)
}

/// `area`, for words that more than one screen shows: the element is `id`, what is typed is kept
/// under `key`.
pub fn area_under(
    app: &App,
    k: &Tokens,
    id: &str,
    key: &str,
    label: &str,
    saved: &str,
    rows: u32,
) -> Field {
    let typed = key.to_owned();
    let field = text_area(id.to_owned())
        .label(label)
        .value(app.forms.value(key, saved))
        .on_change(move |app: &mut App, _, new| {
            app.state.pages.saves.edit(&typed);
            app.forms.set(&typed, new)
        })
        .min_rows(rows)
        .max_rows(rows)
        .resizable(FIELD_H, RESIZE_MAX_H);
    Field::new(id, field, true, k)
}

/// The tallest a person can drag a text area to. The page's has no limit but the window's; weft
/// wants one, and no window of the app is taller.
pub const RESIZE_MAX_H: f32 = 4000.0;

/// `select`: the chosen option's words and a chevron, in the text field's fill; pressed it opens
/// the list of `options` against itself. The words are the page's own size (`--size-ui`).
/// `options` are `(value, words)`; the one that is `current` is chosen, and none is when `current`
/// is not among them (then `label` shows). Choosing one runs `pick` with its value; the caller sets
/// the width (`--control-w` at a row's end). Whether the list is open is kept under `key`, and the
/// trigger has that key; the options are keyed `<key>:list:<position>`.
pub fn select(
    app: &App,
    ui: &Cx,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    current: &str,
    pick: impl Fn(&mut App, &str) + 'static,
) -> V {
    dropdown(app, ui, key, label, options, &[], current, pick, true)
}

/// [`select`] where the options whose values are in `off` are listed and cannot be chosen
/// (`<option disabled>`): they are dimmed, take no focus (the arrows go past them) and do nothing
/// when pressed.
#[allow(clippy::too_many_arguments)]
pub fn select_with_off(
    app: &App,
    ui: &Cx,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    off: &[&str],
    current: &str,
    pick: impl Fn(&mut App, &str) + 'static,
) -> V {
    dropdown(app, ui, key, label, options, off, current, pick, true)
}

/// `.setting .control > select`: a select at a row's end, powered by [`weft_kit::Select`].
pub fn row_select(
    app: &App,
    ui: &Cx,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    current: &str,
    pick: impl Fn(&mut App, &str) + 'static,
) -> V {
    dropdown(app, ui, key, label, options, &[], current, pick, false)
}

/// [`row_select`] with options that cannot be chosen, as [`select_with_off`].
#[allow(clippy::too_many_arguments)]
pub fn row_select_with_off(
    app: &App,
    ui: &Cx,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    off: &[&str],
    current: &str,
    pick: impl Fn(&mut App, &str) + 'static,
) -> V {
    dropdown(app, ui, key, label, options, off, current, pick, false)
}

/// The select both are made of, powered by [`weft_kit::Select`]: `field` is the one in the text
/// field's fill; otherwise the one at a row's end.
#[allow(clippy::too_many_arguments)]
fn dropdown(
    app: &App,
    ui: &Cx,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    off: &[&str],
    current: &str,
    pick: impl Fn(&mut App, &str) + 'static,
    field: bool,
) -> V {
    let k = Tokens::of(ui.scheme());
    let open = app.forms.is_open(key);
    let chosen = options.iter().position(|&(value, _)| value == current);
    let owned = key.to_owned();
    let values: Vec<String> = options.iter().map(|&(v, _)| v.to_owned()).collect();
    let mut sel = Select::new(key.to_owned(), label)
        .selected(chosen)
        .open(open)
        .on_open(move |app: &mut App, to| app.forms.set_open(&owned, to))
        .on_choose(move |app: &mut App, idx| {
            if let Some(value) = values.get(idx) {
                pick(app, value);
            }
        });
    for &(value, name) in options {
        sel = if off.contains(&value) {
            sel.disabled_option(name)
        } else {
            sel.option(name)
        };
    }
    // The kit sets a field's words a px under `text.sm`, which in the window's theme is code's
    // size: this theme's is such that the words are the page's.
    let trigger = controls::kit_cx_sized(ui.scheme(), SIZE_UI + 1.0, LEADING, |cx| sel.build(cx))
        .h(FIELD_H)
        .pad_start(FIELD_PAD)
        .radius(RADIUS_M)
        .border(0.0, Color::TRANSPARENT);
    if field || open {
        trigger.fill(k.bg_field)
    } else {
        trigger.fill(k.bg_field).hover_fill(k.field_active())
    }
}

/// `.codeblock`: a code, an address or a fingerprint, with its Copy button. Its words are
/// `code`'s: `max(.92em, --size-small)` of the 13 px line, so 12 px, on the line of the page.
pub fn code(k: &Tokens, key: &str, shown: &str) -> V {
    let copied = shown.to_owned();
    row()
        .gap(SPACE_2)
        .align(Align::Start)
        .pad_xy(0.0, SPACE_1)
        .child(
            row()
                .w(0.0)
                .grow(1.0)
                // One line of it is as high as the button beside it.
                .pad_xy(SPACE_3, (FIELD_H - LEADING) / 2.0)
                .radius(RADIUS_M)
                .fill(k.tile_fill())
                .child(
                    mono(shown, SIZE_SMALL, LEADING, k.fg)
                        .w(0.0)
                        .grow(1.0)
                        .selectable(),
                ),
        )
        .child(
            action(k, format!("copy-{key}"), "Copy", Kind::Fill, false, true)
                .on_press_with(move |_, act| act.copy(copied.clone())),
        )
}

/// `.actions`: buttons side by side.
pub fn actions(buttons: Vec<V>) -> V {
    wrap_row()
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .align(Align::Center)
        .children(buttons)
}

/// A line of a list (`.rows li` on a group's plain rows): what it is and its buttons at the end.
pub fn list_row(k: &Tokens, what: &str, hint: Option<&str>, buttons: Vec<V>) -> V {
    let name = setting_name(k, what, hint).w(0.0).grow(1.0);
    if buttons.is_empty() {
        return row()
            .min_h(ROW_H_L)
            .pad_xy(0.0, SPACE_2)
            .align(Align::Center)
            .child(name);
    }
    beside(name, NAME_MIN_W, actions(buttons))
}

/// `.rows li`: a tile of its own, another tone than the page, with no line round it.
pub fn tile(k: &Tokens, content: Vec<V>) -> V {
    col()
        .min_h(ROW_H_L)
        .pad(SPACE_4)
        .gap(PART_GAP)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .children(content)
}

/// What is under a page's header: a column that scrolls, `--space-5` in from the sheet's edges, its
/// content no wider than `max_w`.
pub fn page(key: &str, max_w: f32, content: V) -> V {
    col()
        .key(key.to_owned())
        .enter(controls::arrive())
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .align(Align::Center)
        .pad_xy(SPACE_5, SPACE_2)
        .child(col().w_full().max_w(max_w).child(content))
        .child(page_end(key))
}

/// What marks the end of the page `key` for [`to_top`]. It takes no room.
pub(crate) fn page_end(key: &str) -> V {
    col().key(format!("{key}-end"))
}

/// Brings the group `key` to the top of `page`: from the page's end, or it would come in at the
/// bottom. (`Act::scroll_to_end` holds on to the end and takes the page back there.)
pub(crate) fn to_top(act: &mut weft::Act, page: &str, key: String) {
    act.scroll_into_view(format!("{page}-end"));
    act.scroll_into_view(key);
}
