//! What the bot's Settings is made of beyond `forms`: a row (`.setting`) that has the "Saved" and
//! the error of its control, in the three places the page puts a control (at the row's end, as a
//! field across the rest of it, or under the title); the words of a row that has code in them; and
//! the keys of what the screen asks for and keeps, which all start `bot:<id>:`.

use crate::addons::Flow;
use crate::app::App;
use crate::controls::words;
use crate::forms;
use crate::state::Bot;
use crate::tokens::*;
use std::rc::Rc;
use weft::{
    Align, Cx, Edges, El, Justify, Placement, Role, Span, col, el, rich, row, span, wrap_row,
};

type V = El<App>;

/// What a part of the screen needs of the window: the tokens, the bot it is for and what the
/// window knows. Every key it makes starts with the bot's own, `bot:<id>:`.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub app: &'a App,
    /// The window as the view finds it: weft's controls read the theme and the focus from it.
    pub ui: &'a Cx<'a>,
    pub k: &'a Tokens,
    pub bot: &'a Bot,
}

impl Ctx<'_> {
    /// The key of what is kept, typed or asked of the service under `name`, for this bot.
    pub fn key(&self, name: &str) -> String {
        key(&self.bot.id, name)
    }

    /// What the field under `name` shows: what was typed, else `saved`.
    pub fn typed<'s>(&'s self, name: &str, saved: &'s str) -> &'s str {
        self.app.forms.value(&self.key(name), saved)
    }

    /// A select under `name` (`forms::row_select`), at least `--control-w` wide (wider when its words are: they are not cut): the control at a row's end.
    pub fn select(
        &self,
        name: &str,
        label: &str,
        options: &[(&str, &str)],
        current: &str,
        pick: impl Fn(&mut App, &str) + 'static,
    ) -> V {
        forms::row_select(
            self.app,
            self.ui,
            &self.key(name),
            label,
            options,
            current,
            pick,
        )
        .min_w(CONTROL_W)
    }

    /// Why the change under `name` did not go.
    pub fn failure(&self, name: &str) -> Option<String> {
        self.app
            .state
            .pages
            .saves
            .error(&self.key(name))
            .map(str::to_owned)
    }

    /// The change under `name` went, and nothing has been changed since.
    pub fn saved(&self, name: &str) -> bool {
        self.app.state.pages.saves.saved(&self.key(name))
    }
}

/// The key of `name` for the bot `id`.
pub fn key(id: &str, name: &str) -> String {
    format!("bot:{id}:{name}")
}

/// A line of what the screen asks the service to change: the control under `name` is edited again
/// (its "Saved" goes) and the change is run. Nothing is read again after it: the service says what
/// changed (`bots_changed`, `permissions_changed`).
pub fn run(app: &mut App, id: &str, name: &str, command: &str, fields: serde_json::Value) {
    let key = key(id, name);
    app.state.pages.saves.edit(&key);
    app.run(&key, command, fields, &[]);
}

/// What a row says under its title.
pub enum Hint {
    None,
    Plain(String),
    /// Words with code among them.
    Rich(Vec<Span>),
}

impl From<&str> for Hint {
    fn from(s: &str) -> Hint {
        Hint::Plain(s.to_owned())
    }
}

impl From<Option<&str>> for Hint {
    fn from(s: Option<&str>) -> Hint {
        s.map_or(Hint::None, Hint::from)
    }
}

/// `code`: a text in the monospace font on a fill, in the line of the words around it.
pub fn code_span(k: &Tokens, text: &str) -> Span {
    span(text.to_owned()).mono().background(k.fill())
}

/// Where a row's control goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// At the end of the row, after the title (`.setting`): a switch, a button, a short field.
    End,
    /// After the title, and across the rest of the row: a text field with no line under its title.
    Field,
    /// Under the title and its line, as wide as the column (`.setting.wide`, and the field of a
    /// row that has a line): a text of several lines, a field, a choice.
    Under,
}

/// One row of a group of settings (`.setting`): its title and one small line, its control, the
/// control's "Saved" and why it failed.
pub struct Row<'a> {
    cx: Ctx<'a>,
    what: String,
    icon: Option<V>,
    hint: Hint,
    place: Place,
    saved: Option<bool>,
    error: Option<String>,
}

/// A row titled `what`, its control at the end.
pub fn row_of<'a>(cx: Ctx<'a>, what: &str) -> Row<'a> {
    Row {
        cx,
        what: what.to_owned(),
        icon: None,
        hint: Hint::None,
        place: Place::End,
        saved: None,
        error: None,
    }
}

impl Row<'_> {
    /// An optional leading icon rendered beside the row's title.
    pub fn icon(mut self, icon: Option<V>) -> Self {
        self.icon = icon;
        self
    }

    pub fn hint(mut self, hint: impl Into<Hint>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn place(mut self, place: Place) -> Self {
        self.place = place;
        self
    }

    /// The control saves at once: "Saved" shows beside it when the change under `name` went.
    pub fn saved(mut self, name: &str) -> Self {
        self.saved = Some(self.cx.saved(name));
        self
    }

    /// As `saved`, for a control that has "Saved" only when `shown`.
    pub fn saved_if(mut self, name: &str, shown: bool) -> Self {
        self.saved = Some(shown && self.cx.saved(name));
        self
    }

    /// Why the change under `name` did not go.
    pub fn failing(mut self, name: &str) -> Self {
        self.error = self.cx.failure(name);
        self
    }

    /// Words of the row's own for the error, in place of the service's.
    pub fn error(mut self, error: Option<String>) -> Self {
        self.error = error;
        self
    }

    /// The row, with `control`.
    pub fn control(self, control: V) -> V {
        let k = self.cx.k;
        let title = match self.icon {
            Some(mark) => row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(mark)
                .child(words(&self.what, SIZE_UI, LEADING, k.fg)),
            None => words(&self.what, SIZE_UI, LEADING, k.fg),
        };
        let mut name = col().child(title);
        match self.hint {
            Hint::None => {}
            Hint::Plain(s) => name = name.child(words(&s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
            Hint::Rich(spans) => {
                name = name.child(
                    rich(spans)
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .color(k.fg_muted),
                )
            }
        }
        let saved = self.saved.map(|on| {
            if on {
                saved_line(k)
            } else {
                // The empty `.saved` is a flex item too: it takes its gap.
                el().size(0.0, 0.0)
            }
        });
        let error = self.error.map(|message| {
            words(&message, SIZE_SMALL, LEADING_SMALL, k.danger)
                .role(Role::Alert)
                .pad_edges(edges_below(SPACE_1))
        });
        let mut body = match self.place {
            Place::End => {
                // In a narrow window the control goes under the name rather than crush it.
                let line = wrap_row()
                    .gap(SPACE_4)
                    .line_gap(SPACE_2)
                    .align(Align::Center)
                    .child(name.w(0.0).grow(1.0).min_w(NAME_MIN_W))
                    .child(
                        row()
                            .gap(SPACE_2)
                            .align(Align::Center)
                            .justify(Justify::End)
                            .shrink(0.0)
                            .children(saved)
                            .child(control),
                    );
                col().gap(0.0).child(line)
            }
            Place::Field => {
                let line = row()
                    .gap(SPACE_4)
                    .align(Align::Center)
                    .child(name.shrink(0.0))
                    .child(
                        row()
                            .gap(SPACE_2)
                            .align(Align::Center)
                            .grow(1.0)
                            .w(0.0)
                            .children(saved)
                            .child(control.grow(1.0).w(0.0)),
                    );
                col().child(line)
            }
            Place::Under => col().gap(SPACE_2).child(name).child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(control.grow(1.0).w(0.0))
                    .children(saved),
            ),
        };
        if let Some(error) = error {
            body = body.child(error);
        }
        body.min_h(ROW_H)
            .pad_xy(0.0, SPACE_1)
            .justify(Justify::Center)
    }
}

/// `.saved`: its line is the page's own (`body`'s), not the small one.
fn saved_line(k: &Tokens) -> V {
    words("✓ Saved", SIZE_SMALL, LEADING, k.fg_muted)
}

/// "✓ Saved" by the control under `name`, when that went and was not edited since.
pub fn saved_by(cx: Ctx<'_>, name: &str) -> Option<V> {
    cx.saved(name).then(|| saved_line(cx.k))
}

/// Padding under a line only.
fn edges_below(bottom: f32) -> weft::Edges {
    weft::Edges {
        top: 0.0,
        right: 0.0,
        bottom,
        left: 0.0,
    }
}

/// A switch row (`input[role=switch]` at the end of a `.setting.inline`): `label` names the switch
/// for assistive tools; the title and its line are the row's.
pub fn switch_row(
    cx: Ctx<'_>,
    name: &str,
    title: &str,
    hint: Option<&str>,
    on: bool,
    enabled: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> V {
    row_of(cx, title)
        .hint(hint)
        .saved(name)
        .failing(name)
        .control(forms::bare_switch(
            cx.k,
            cx.key(name),
            title,
            on,
            enabled,
            toggle,
        ))
}

/// `Problem`: a line of a group saying why the change under `name` did not go.
pub fn problem(cx: Ctx<'_>, name: &str) -> Option<V> {
    cx.failure(name)
        .map(|message| forms::error(cx.k, &message).pad_xy(0.0, SPACE_2))
}

/// The characters of `n` with thousands apart by commas (`Intl.NumberFormat("en")`).
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What the page asks in a dialog (`.sheet`): the scrim over the whole window, and in its middle
/// the raised card with its words, which scroll when they are many, and its buttons under them,
/// always in sight. Esc, a press on the scrim and the buttons that call `close` shut it; `focus` is
/// the key of the button that holds the focus when it opens (else the first).
pub fn sheet(
    cx: Ctx<'_>,
    key: String,
    title: &str,
    body: Flow,
    actions: V,
    focus: Option<String>,
    close: impl Fn(&mut App) + 'static,
) -> V {
    let k = cx.k;
    let (window_w, window_h) = cx.ui.size();
    let room = window_h - 2.0 * SPACE_4;
    let actions_h = CONTROL_H + SPACE_2 + SPACE_4;
    let close: Rc<dyn Fn(&mut App)> = Rc::new(close);
    let (dismiss, press) = (Rc::clone(&close), close);
    let card = col()
        .key(key.clone())
        .role(Role::Dialog)
        .label(title)
        .w_full()
        .max_w(THREAD_W)
        .max_h(room)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme))
        // A press on the card is not one on the scrim.
        .on_press(|_: &mut App| {})
        .child(
            col()
                .key(format!("{key}-body"))
                .scroll_y()
                .shrink(1.0)
                .max_h(room - actions_h)
                .pad_edges(Edges {
                    top: 0.0,
                    right: SPACE_5,
                    bottom: 0.0,
                    left: SPACE_5,
                })
                .child(body.col()),
        )
        .child(
            row()
                .shrink(0.0)
                .pad_edges(Edges {
                    top: SPACE_2,
                    right: SPACE_5,
                    bottom: SPACE_4,
                    left: SPACE_5,
                })
                .child(actions),
        );
    let mut scrim = weft::overlay()
        .key(format!("{key}-scrim"))
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .placement(Placement::default().margin(0.0))
        .on_dismiss(move |app: &mut App| dismiss(app))
        .size(window_w, window_h)
        .pad(SPACE_4)
        .fill(k.scrim)
        .center()
        .on_press(move |app: &mut App| press(app));
    if let Some(focus) = focus {
        scrim = scrim.initial_focus(focus);
    }
    scrim.child(card.enter(crate::controls::rise()))
}

/// `.sheet > form > h2:first-child`.
pub fn sheet_title(k: &Tokens, title: &str) -> V {
    words(title, SIZE_TITLE, LEADING, k.fg)
        .weight(WEIGHT_STRONG)
        .role(Role::Heading)
}

/// `.sheet h3`.
pub fn sheet_heading(k: &Tokens, title: &str) -> V {
    words(title, SIZE_UI, LEADING, k.fg)
        .weight(WEIGHT_STRONG)
        .role(Role::Heading)
}

/// `.sheet ul:not(.rows)`: a line each, with its bullet set in `--space-4`.
pub fn sheet_list(k: &Tokens, lines: &[String]) -> V {
    col().children(lines.iter().map(|line| {
        row()
            .child(
                words("•", SIZE_UI, LEADING, k.fg)
                    .w(SPACE_4)
                    .shrink(0.0)
                    .center(),
            )
            .child(words(line, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0))
    }))
}

/// `.sheet button.danger`: what cannot be taken back, on the colour of danger.
pub fn sheet_danger(k: &Tokens, key: String, label: &str, enabled: bool) -> V {
    crate::controls::button(k, key, label, !enabled)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(k.danger)
        .justify(Justify::Center)
        .child(
            weft::text(label)
                .max_lines(1)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(k.on_danger),
        )
}
