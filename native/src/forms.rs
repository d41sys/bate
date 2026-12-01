//! What the screens of settings and add-ons are made of: `.group`, `.setting`, the switch, the
//! text field, the select, a note, an error, a code with its Copy. Each is the rule of
//! `style.css` for that class, in tokens; a screen is these and its own words.
//!
//! The page has a select where a setting is one of a few things: weft's `select`, which opens its
//! list against itself (whether it is open is kept by key in [`Forms`], with the text typed into
//! a field until it is saved, so a screen holds no state of its own for either).

use crate::app::App;
use crate::controls::{self, mono, words};
use crate::tokens::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use weft::motion::Motion;
use weft::{
    Align, ColorExt, Cx, El, Justify, Role, col, el, row, text, text_area, text_field, wrap_row,
};

type V = El<App>;

/// What is typed into fields and what is opened, by key, for as long as the screen is shown.
#[derive(Debug, Default)]
pub struct Forms {
    typed: HashMap<String, String>,
    open: HashSet<String>,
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
    }

    /// The field is shown as the service has it again (it was saved, or the edit was dropped).
    pub fn forget(&mut self, key: &str) {
        self.typed.remove(key);
    }

    /// Everything of a screen that is left.
    pub fn forget_prefix(&mut self, prefix: &str) {
        self.typed.retain(|k, _| !k.starts_with(prefix));
        self.open.retain(|k| !k.starts_with(prefix));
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

/// Which of the page's buttons: `button`, `.primary`, `.danger`, `.ghost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fill,
    Primary,
    Danger,
    Ghost,
}

/// A button as the page draws it: a control high (`.small`: a small control), its words, and the
/// fill, ink and hover of its kind. `enabled` false dims it and takes its press away.
pub fn action(
    k: &Tokens,
    key: impl Into<String>,
    words_of: &str,
    kind: Kind,
    small: bool,
    enabled: bool,
) -> V {
    let (fill, hover, ink) = match kind {
        Kind::Fill => (k.tile_fill(), k.tile_fill_hover(), k.fg),
        Kind::Primary => (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink),
        Kind::Danger => (
            weft::Color::TRANSPARENT,
            k.danger.with_alpha(0.12),
            k.danger,
        ),
        Kind::Ghost => (weft::Color::TRANSPARENT, k.bg_hover, k.fg_muted),
    };
    let (size, leading, height, pad) = if small {
        (SIZE_SMALL, LEADING_SMALL, CONTROL_H_SMALL, SPACE_2)
    } else {
        (SIZE_UI, LEADING, CONTROL_H, SPACE_3)
    };
    let b = controls::button(k, key.into(), words_of, !enabled)
        .h(height)
        .pad_xy(pad, 0.0)
        .fill(fill)
        .justify(Justify::Center)
        .child(
            text(words_of)
                .max_lines(1)
                .font_size(size)
                .line_height(leading)
                .weight(500)
                .color(ink),
        );
    if enabled { b.hover_fill(hover) } else { b }
}

/// `h2` over the rows of a group (`.group`): the heading in the quiet colour, then the rows with
/// no well. Groups follow each other a `--space-5` apart (`stack`).
pub fn group(k: &Tokens, id: &str, title: &str, rows: Vec<V>) -> V {
    col()
        .key(format!("group-{id}"))
        .gap(SPACE_1)
        .child(
            words(title, SIZE_UI, LEADING, k.fg_muted)
                .weight(500)
                .role(Role::Heading),
        )
        .child(col().children(rows))
}

/// Groups, headings and the like one under another, `--space-5` apart.
pub fn stack(children: Vec<V>) -> V {
    col().gap(SPACE_5).children(children)
}

/// `.head`: a section's heading with its one action at the end.
pub fn head(k: &Tokens, title: &str, action: Option<V>) -> V {
    let mut r = row().align(Align::Center).gap(SPACE_3).child(
        words(title, SIZE_UI, LEADING, k.fg_muted)
            .weight(500)
            .role(Role::Heading)
            .grow(1.0)
            .w(0.0),
    );
    if let Some(action) = action {
        r = r.child(action);
    }
    r
}

/// `.setting`: its name and one small line at the start, its control at the end. A control wide
/// as a text field has the rest of the row (`wide`: under the name).
pub fn setting(k: &Tokens, what: &str, hint: Option<&str>, control: V) -> V {
    let mut name = col()
        .w(0.0)
        .grow(1.0)
        .child(words(what, SIZE_UI, LEADING, k.fg));
    if let Some(hint) = hint {
        name = name.child(words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    }
    row()
        .min_h(ROW_H)
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_4)
        .align(Align::Center)
        .child(name)
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .shrink(0.0)
                .child(control),
        )
}

/// `.setting.wide`: the name and its line, and under them the control as wide as the column.
pub fn setting_wide(k: &Tokens, what: &str, hint: Option<&str>, control: V) -> V {
    let mut name = col().child(words(what, SIZE_UI, LEADING, k.fg));
    if let Some(hint) = hint {
        name = name.child(words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    }
    col()
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_2)
        .child(name)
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

/// A switch that takes effect at once (`input[role=switch]`): a track `--switch-w` by `--switch-h`
/// and a knob that goes to its end, with the words beside it.
pub fn switch(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    on: bool,
    enabled: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    let knob = el()
        .size(SWITCH_H - SPACE_1, SWITCH_H - SPACE_1)
        .radius(RADIUS_PILL)
        .fill(if on { k.on_ink } else { k.bg })
        .animate(Motion::ease(FAST));
    let track = row()
        .size(SWITCH_W, SWITCH_H)
        .shrink(0.0)
        .pad(SPACE_0)
        .align(Align::Center)
        .justify(if on { Justify::End } else { Justify::Start })
        .radius(RADIUS_PILL)
        .fill(if on { k.ink } else { k.border_field })
        .child(knob);
    let b = controls::button(k, key.into(), label, !enabled)
        .role(Role::Switch)
        .checked(on)
        .h(CONTROL_H_SMALL)
        .gap(SPACE_2)
        .child(track)
        .child(words(label, SIZE_UI, LEADING, k.fg));
    if enabled { b.on_press(toggle) } else { b }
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
    let knob = el()
        .size(SWITCH_H - SPACE_1, SWITCH_H - SPACE_1)
        .radius(RADIUS_PILL)
        .fill(if on { k.on_ink } else { k.bg })
        .animate(Motion::ease(FAST));
    let b = controls::button(k, key.into(), label, !enabled)
        .role(Role::Switch)
        .checked(on)
        .size(SWITCH_W, SWITCH_H)
        .pad(SPACE_0)
        .justify(if on { Justify::End } else { Justify::Start })
        .radius(RADIUS_PILL)
        .fill(if on { k.ink } else { k.border_field })
        .child(knob);
    if enabled { b.on_press(toggle) } else { b }
}

/// The look of a text field and a text area: a grey fill with no edge, the ring where the words go.
fn fielded(field: V, k: &Tokens) -> V {
    field
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .focus_ring(k.accent)
}

/// `input`: one line, `--control-h` high. It shows what is typed under `key`, else `saved`; the
/// caller sets the width, the placeholder and what Enter does.
pub fn field(app: &App, k: &Tokens, key: &str, label: &str, saved: &str) -> V {
    let typed = key.to_owned();
    fielded(
        text_field(key.to_owned())
            .label(label)
            .value(app.forms.value(key, saved))
            .on_change(move |app: &mut App, _, new| {
                app.state.pages.saves.edit(&typed);
                app.forms.set(&typed, new)
            })
            .h(CONTROL_H)
            .pad_xy(SPACE_3, 0.0),
        k,
    )
}

/// `input type=number`: digits only.
pub fn number(app: &App, k: &Tokens, key: &str, label: &str, saved: &str) -> V {
    let typed = key.to_owned();
    fielded(
        text_field(key.to_owned())
            .label(label)
            .value(app.forms.value(key, saved))
            .max_len(9)
            .on_change(move |app: &mut App, _, new| {
                app.state.pages.saves.edit(&typed);
                let digits: String = new.chars().filter(char::is_ascii_digit).collect();
                app.forms.set(&typed, &digits)
            })
            .h(CONTROL_H)
            .pad_xy(SPACE_3, 0.0),
        k,
    )
}

/// `textarea`: `rows` lines are shown, as `rows` of the page's element does, and it scrolls past
/// them. It has the handle of `resize: vertical` (`textarea` in `style.css`): dragged, it is as
/// short as a control (`min-height: var(--control-h)`) and as tall as `RESIZE_MAX_H`.
pub fn area(app: &App, k: &Tokens, key: &str, label: &str, saved: &str, rows: u32) -> V {
    let typed = key.to_owned();
    fielded(
        text_area(key.to_owned())
            .label(label)
            .value(app.forms.value(key, saved))
            .on_change(move |app: &mut App, _, new| {
                app.state.pages.saves.edit(&typed);
                app.forms.set(&typed, new)
            })
            .min_rows(rows)
            .max_rows(rows)
            .resizable(CONTROL_H, RESIZE_MAX_H)
            .pad_xy(SPACE_3, SPACE_2),
        k,
    )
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

/// What a select shares between its trigger and its list: opening or closing it, and choosing.
type Opens = Rc<dyn Fn(&mut App, bool)>;
type Picks = Rc<dyn Fn(&mut App, &str)>;

/// The width of the column that holds the check in a list of options.
const CHECK_SLOT: f32 = 16.0;

/// `.setting .control > select`: a select at a row's end is the chosen words and a chevron, right
/// aligned, with no fill until the pointer is over it (or its list is open); the words are the
/// row's own size. Otherwise as [`select`]: the same keys, the same list against the trigger.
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

/// The select both are made of: `field` is the one in the text field's fill, the words from the
/// start; otherwise the one at a row's end.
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
    let theme = ui.theme();
    let open = app.forms.is_open(key);
    let chosen = options.iter().position(|&(value, _)| value == current);
    let shown = chosen.map_or(label, |at| options[at].1);
    let owned = key.to_owned();
    let set_open: Opens = Rc::new(move |app, on| app.forms.set_open(&owned, on));
    let toggle = Rc::clone(&set_open);
    let arrows = Rc::clone(&set_open);
    let mut trigger = row()
        .key(key.to_owned())
        .role(Role::ComboBox)
        .label(shown)
        .expanded(open)
        .focusable()
        .align(Align::Center)
        .justify(if field { Justify::Start } else { Justify::End })
        .gap(SPACE_1)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .radius(RADIUS_M)
        .fill(if open || field {
            k.bg_field
        } else {
            weft::Color::TRANSPARENT
        })
        .hover_fill(k.bg_field)
        .focus_ring(k.accent)
        .child(
            text(shown)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg)
                .grow(if field { 1.0 } else { 0.0 }),
        )
        .child(
            weft::icon(weft::Builtin::ChevronDown)
                .size(12.0)
                .color(k.fg_muted)
                .el(),
        )
        .on_press(move |app: &mut App| toggle(app, !open))
        .on_key(move |app: &mut App, ev: &weft::KeyEvent| {
            if !open && matches!(ev.key.as_str(), "ArrowDown" | "ArrowUp") {
                arrows(app, true);
                return true;
            }
            false
        });
    if open {
        let list_key = format!("{key}:list");
        let dismiss = Rc::clone(&set_open);
        let mut list = weft::overlay()
            .key(list_key.clone())
            .role(Role::ListBox)
            .anchor(key.to_owned())
            .placement(
                weft::Placement::default()
                    .side(weft::Side::Bottom)
                    .cross(weft::Cross::Start),
            )
            .arrow_nav(weft::Nav::Vertical)
            .match_anchor_width()
            .on_dismiss(move |app: &mut App| dismiss(app, false));
        if let Some(at) = chosen.filter(|&at| !off.contains(&options[at].0)) {
            list = list.initial_focus(format!("{list_key}:{at}"));
        }
        let pick: Picks = Rc::new(pick);
        let rows: Vec<V> = options
            .iter()
            .enumerate()
            .map(|(at, &(value, name))| {
                let option_key = format!("{list_key}:{at}");
                let cannot = off.contains(&value);
                let on = !cannot && ui.is_focused(&option_key);
                let ink = if on {
                    k.on_ink
                } else if cannot {
                    k.fg_muted
                } else {
                    k.fg
                };
                let mark = if chosen == Some(at) {
                    weft::icon(weft::Builtin::Check)
                        .size(CHECK_SLOT - 2.0)
                        .color(ink)
                        .el()
                } else {
                    el()
                };
                let (close, choose, value) =
                    (Rc::clone(&set_open), Rc::clone(&pick), value.to_owned());
                let hovered = option_key.clone();
                row()
                    .key(option_key)
                    .role(Role::Option)
                    .label(name)
                    .selected(chosen == Some(at))
                    .disabled(cannot)
                    .focusable()
                    .focus_ring(weft::Color::TRANSPARENT)
                    .align(Align::Center)
                    .gap(SPACE_2)
                    .pad_xy(SPACE_3, SPACE_2)
                    .radius(RADIUS_S)
                    .fill(if on {
                        k.accent
                    } else {
                        weft::Color::TRANSPARENT
                    })
                    .child(mark.w(CHECK_SLOT).h(CHECK_SLOT))
                    .child(
                        text(name)
                            .font_size(SIZE_UI)
                            .line_height(LEADING)
                            .color(ink)
                            .grow(1.0),
                    )
                    .on_hover_with(move |_, act, over| {
                        if over {
                            act.focus(hovered.as_str());
                        }
                    })
                    .on_press(move |app: &mut App| {
                        close(app, false);
                        choose(app, &value);
                    })
            })
            .collect();
        trigger = trigger.child(
            list.child(
                col()
                    .pad(SPACE_1)
                    .fill(theme.colors.overlay)
                    .border(1.0, k.border)
                    .radius(RADIUS_M)
                    .shadow(theme.shadows.high)
                    .min_w(160.0)
                    .children(rows),
            ),
        );
    }
    trigger
}

/// A choice among a few that the page makes with buttons, not a select: `options` are
/// `(value, words)`; the one that is `current` is on the main colour. Pressing one runs `pick`
/// with its value. The buttons are keyed `<key>-<value>`.
pub fn choice(
    k: &Tokens,
    key: &str,
    label: &str,
    options: &[(&str, &str)],
    current: &str,
    pick: impl Fn(&mut App, &str) + Clone + 'static,
) -> V {
    let mut buttons = wrap_row()
        .gap(SPACE_1)
        .line_gap(SPACE_1)
        .role(Role::Group)
        .label(label);
    for &(value, shown) in options {
        let on = value == current;
        let name = if value.is_empty() { "default" } else { value };
        let (fill, hover, ink) = if on {
            (k.ink, k.ink, k.on_ink)
        } else {
            (k.tile_fill(), k.tile_fill_hover(), k.fg)
        };
        let (pick, value) = (pick.clone(), value.to_owned());
        buttons = buttons.child(
            controls::button(k, format!("{key}-{name}"), shown, false)
                .checked(on)
                .h(CONTROL_H_SMALL)
                .pad_xy(SPACE_2, 0.0)
                .fill(fill)
                .hover_fill(hover)
                .on_press(move |app: &mut App| pick(app, &value))
                .child(
                    text(shown)
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .weight(500)
                        .color(ink),
                ),
        );
    }
    buttons
}

/// `.codeblock`: a code, an address or a fingerprint, with its Copy button. Its words are
/// `code`'s: `max(.92em, --size-small)` of the 13 px line, so 12 px, on the line of the page.
pub fn code(k: &Tokens, key: &str, shown: &str) -> V {
    let copied = shown.to_owned();
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .pad_xy(0.0, SPACE_2)
        .child(
            row()
                .w(0.0)
                .grow(1.0)
                .pad_xy(SPACE_4, SPACE_3)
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
            action(k, format!("copy-{key}"), "Copy", Kind::Fill, true, true)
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
    let mut name = col()
        .w(0.0)
        .grow(1.0)
        .child(words(what, SIZE_UI, LEADING, k.fg));
    if let Some(hint) = hint {
        name = name.child(words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    }
    row()
        .min_h(ROW_H_L)
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_3)
        .align(Align::Center)
        .child(name)
        .child(actions(buttons))
}

/// `.rows li`: a tile of its own, a step up from the page.
pub fn tile(k: &Tokens, content: Vec<V>) -> V {
    col()
        .min_h(ROW_H_L)
        .pad_xy(SPACE_4, SPACE_2)
        .gap(SPACE_1)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .children(content)
}

/// `main > header` of a page that is not a conversation: its title at the sheet's start edge, the
/// name of its own page after it in the quiet colour, and what it does at the end.
pub fn page_header(k: &Tokens, title: &str, page: Option<&str>, trailing: Vec<V>) -> V {
    let mut name = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .w(0.0)
        .grow(1.0)
        .child(
            text(title)
                .role(Role::Heading)
                .max_lines(1)
                .font_size(SIZE_HEAD)
                .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
                .line_height(LEADING_HEAD)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        );
    if let Some(page) = page {
        name = name.child(
            text(page)
                .max_lines(1)
                .font_size(SIZE_HEAD)
                .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
                .line_height(LEADING_HEAD)
                .color(k.fg_muted),
        );
    }
    row()
        .key("header")
        .h(HEAD_H)
        .shrink(0.0)
        .pad_xy(SPACE_5, 0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(name)
        .children(trailing)
}

/// What is under a page's header: a column that scrolls, `--space-5` in from the sheet's edges, its
/// content no wider than `max_w`.
pub fn page(key: &str, max_w: f32, content: V) -> V {
    col()
        .key(key.to_owned())
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .pad_xy(SPACE_5, SPACE_2)
        .child(col().w_full().max_w(max_w).child(content))
}
