//! The page for making a bot (`NewBot.tsx`, ⌘N): cards that fill the form, a name, what the bot is
//! for and its icon, and a bot made from a file (`Export bot` of a bot's settings).
//!
//! Create sends `create_bot` with the name; when a purpose or an icon is set it then sends
//! `set_bot` with them, and the new bot opens. A refusal of `create_bot` shows by the button; a
//! refusal of `set_bot` is the banner's (the bot exists, and its Settings have the rest). A file
//! is read first (`preview_bot_file`): what it holds is shown in a sheet, and Import sends
//! `import_bot` with the path and the hash it was shown for.
//!
//! What is typed and what is on its way is kept by key (`newbot:`), so that leaving the page
//! forgets all of it.

use crate::app::{App, Screen};
use crate::avatars;
use crate::controls::{self, Tip, words};
use crate::forms::{self, Kind};
use crate::nav::{self, Preview};
use crate::routines::labelled;
use crate::state::Bot;
use crate::tokens::*;
use crate::view::avatar;
use serde_json::json;
use std::path::Path;
use weft::{
    Align, ColorExt, Cx, El, Justify, OpenOptions, Placement, Role, Shadow, Track, col, el,
    overlay, row, text, wrap_row,
};

type V = El<App>;

/// The name box, which has the focus when the page opens.
pub const NAME: &str = "newbot:name";
/// What the bot is for.
pub const PURPOSE: &str = "newbot:purpose";
/// The icon chosen: its name, or empty for the first letter.
pub const ICON_KEY: &str = "newbot:icon";
/// The change that makes the bot, and the one that sets its purpose and icon.
pub const CREATE: &str = "newbot:create";
pub const SET: &str = "newbot:set";
/// The file panel's tag, the file read, and the change that imports it.
pub const IMPORT_PANEL: &str = "newbot-import";
pub const PREVIEW: &str = "newbot:preview";
pub const IMPORT: &str = "newbot:import";
/// The file that was chosen, while its sheet is shown, and the id of the bot once it is made.
const ASKED: &str = "newbot:asked";
const MADE: &str = "newbot:made";

/// What the screen asks for when it is shown: nothing.
pub fn enter(_app: &mut App) -> Vec<String> {
    Vec::new()
}

/// What was typed under `key`.
fn typed<'a>(app: &'a App, key: &str) -> &'a str {
    app.forms.value(key, "")
}

/// The key of the card, the icon or the button called `name`.
pub fn key_of(kind: &str, name: &str) -> String {
    let slug: Vec<String> = name.split_whitespace().map(|w| w.to_lowercase()).collect();
    format!("newbot-{kind}-{}", slug.join("-"))
}

/// Create (or Enter in the name box).
pub fn create(app: &mut App) {
    let name = typed(app, NAME).trim().to_owned();
    let saves = &app.state.pages.saves;
    if name.is_empty() || saves.busy(CREATE) || saves.busy(SET) || app.forms.typed(MADE).is_some() {
        return;
    }
    app.run(CREATE, "create_bot", json!({"name": name}), &[]);
}

/// The bot is made: it opens.
fn opened(app: &mut App, bot: &str) {
    app.open(bot);
    app.go(Screen::Chat);
}

/// What the service said since the last time. A bot that was made gets its purpose and icon; when
/// that is done, or could not be, it opens; a bot that was imported opens. Run after every line
/// taken in.
pub fn after(app: &mut App) {
    if app.screen != Screen::NewBot {
        return;
    }
    let saves = &app.state.pages.saves;
    let id_of = |value: Option<&serde_json::Value>| {
        value
            .and_then(|v| v.pointer("/bot/id"))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    if let Some(id) = id_of(saves.output(IMPORT)) {
        opened(app, &id);
        return;
    }
    if let Some(id) = app.forms.typed(MADE).map(str::to_owned) {
        // Its purpose could not be saved: it opens all the same, and the banner says so.
        if let Some(failure) = saves.failure(SET).cloned() {
            opened(app, &id);
            app.state.error = Some(failure.message);
        } else if saves.output(SET).is_some() {
            opened(app, &id);
        }
        return;
    }
    let Some(id) = id_of(saves.output(CREATE)) else {
        return;
    };
    app.forms.set(MADE, &id);
    let purpose = typed(app, PURPOSE).trim().to_owned();
    let icon = typed(app, ICON_KEY).trim().to_owned();
    if purpose.is_empty() && icon.is_empty() {
        opened(app, &id);
    } else {
        let fields = json!({"bot": id, "instructions": purpose, "avatar": icon});
        app.run(SET, "set_bot", fields, &[]);
    }
}

/// A file was chosen for the import: what it holds is read, and shown before anything is made.
pub fn chosen(app: &mut App, path: &Path) {
    if app.screen != Screen::NewBot {
        return;
    }
    app.state.unwatch(PREVIEW);
    app.state.pages.saves.clear(IMPORT);
    app.forms.set(ASKED, &path.to_string_lossy());
    let fields = json!({"path": path.to_string_lossy()});
    app.run(PREVIEW, "preview_bot_file", fields, &[]);
}

/// The file whose sheet is open, and what the service said it holds.
fn asked(app: &App) -> Option<(String, Preview)> {
    let saves = &app.state.pages.saves;
    if saves.busy(PREVIEW) || saves.error(PREVIEW).is_some() {
        return None;
    }
    let path = app.forms.typed(ASKED).filter(|p| !p.is_empty())?;
    let value = saves.output(PREVIEW)?;
    let preview = serde_json::from_value(value.clone()).ok()?;
    Some((path.to_owned(), preview))
}

/// Import, in the sheet: the bot is made from the file that was shown.
fn import(app: &mut App) {
    if app.state.pages.saves.busy(IMPORT) {
        return;
    }
    if let Some((path, preview)) = asked(app) {
        app.run(
            IMPORT,
            "import_bot",
            json!({"path": path, "sha256": preview.sha256}),
            &[],
        );
    }
}

/// How many cards fit in a row of the page's column (`repeat(auto-fit, minmax(--popover-w, 1fr))`).
fn columns(cx: &Cx) -> usize {
    let (w, _) = cx.size();
    let room = (w - crate::view::side_taken(cx) - SPACE_2 - 2.0 * SPACE_5).clamp(0.0, THREAD_W);
    (((room + SPACE_2) / (POPOVER_W + SPACE_2)).floor() as usize).max(1)
}

/// `.starters button`: a bot's face, its name and what it is for. The card that is the form's
/// start is on the current fill, ringed in the main colour.
fn card(app: &App, k: &Tokens, name: &str, purpose: &str, icon: &str) -> V {
    let on = typed(app, NAME) == name && typed(app, PURPOSE) == purpose;
    let face = Bot {
        name: name.to_owned(),
        avatar: icon.to_owned(),
        ..Bot::default()
    };
    let (name_, purpose_, icon_) = (name.to_owned(), purpose.to_owned(), icon.to_owned());
    let mut b = controls::button(k, key_of("card", name), name, false)
        .checked(on)
        .w_full()
        .h_full()
        .min_w(0.0)
        .align(Align::Start)
        .justify(Justify::Start)
        .gap(SPACE_3)
        .pad(SPACE_4)
        .radius(RADIUS_L)
        .fill(if on { k.bg_current } else { k.fill() })
        .hover_fill(if on { k.bg_current } else { k.fill_hover() })
        .on_press(move |app: &mut App| {
            app.forms.set(NAME, &name_);
            app.forms.set(PURPOSE, &purpose_);
            app.forms.set(ICON_KEY, &icon_);
        })
        .child(avatar(&face, AVATAR, k))
        .child(
            col()
                .gap(SPACE_1)
                .w(0.0)
                .grow(1.0)
                .child(words(name, SIZE_UI, LEADING, k.fg))
                .child(words(purpose, SIZE_SMALL, LEADING, k.fg_muted)),
        );
    if on {
        b = b.shadow(Shadow::inset(0.0, 0.0, 0.0, SPACE_0, k.ink));
    }
    b
}

/// `.starters`: the cards in a grid of the columns that fit.
fn cards(app: &App, cx: &Cx, k: &Tokens) -> V {
    let n = columns(cx);
    el().key("newbot-cards")
        .role(Role::Group)
        .gap(SPACE_2)
        .grid((0..n).map(|_| Track::Fr(1.0)))
        .children(
            nav::CARDS
                .iter()
                .map(|(name, purpose, icon)| card(app, k, name, purpose, icon)),
        )
}

/// `.icon-picker`: the first letter of the name, or one of the icons; the chosen one is ringed.
fn picker(app: &App, k: &Tokens) -> V {
    let current = typed(app, ICON_KEY);
    let letter = typed(app, NAME)
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    let mut cells = wrap_row()
        .key("newbot-icons")
        .gap(SPACE_1)
        .line_gap(SPACE_1)
        .role(Role::Group)
        .label("Icon");
    for choice in std::iter::once("").chain(avatars::names()) {
        let on = choice == current;
        let label = if choice.is_empty() {
            "First letter"
        } else {
            choice
        };
        let slug = if choice.is_empty() { "letter" } else { choice };
        let mut cell = controls::button(k, key_of("icon", slug), label, false)
            .checked(on)
            .size(CONTROL_H, CONTROL_H)
            .center()
            .radius(RADIUS_M)
            .fill(if on { k.bg_current } else { k.fill() })
            .hover_fill(if on { k.bg_current } else { k.fill_hover() })
            .tip(label);
        if on {
            cell = cell.shadow(Shadow::inset(0.0, 0.0, 0.0, SPACE_0, k.ink));
        }
        let picked = choice.to_owned();
        cell = cell.on_press(move |app: &mut App| app.forms.set(ICON_KEY, &picked));
        cells = cells.child(match avatars::sign(choice, ICON, false, k.fg) {
            Some(sign) => cell.child(sign),
            None => cell.child(
                text(letter.clone())
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .weight(WEIGHT_STRONG)
                    .color(k.fg),
            ),
        });
    }
    cells
}

/// `h2`: a quiet heading.
fn heading(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg_muted)
        .weight(500)
        .role(Role::Heading)
}

fn gap(h: f32) -> V {
    el().h(h).shrink(0.0)
}

/// `form button`: the one action the form is for, on the main colour; with no name yet it is grey
/// with quiet words, never dimmed.
fn create_button(k: &Tokens, enabled: bool) -> V {
    let (fill, hover, ink) = if enabled {
        (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink)
    } else {
        (k.fill(), k.fill(), k.fg_muted)
    };
    let b = controls::button(k, "newbot-create".to_owned(), "Create", false)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(fill)
        .justify(Justify::Center)
        .child(
            words("Create", SIZE_UI, LEADING, ink)
                .weight(500)
                .max_lines(1),
        );
    if enabled {
        b.hover_fill(hover).on_press(create)
    } else {
        b.disabled(true)
    }
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let named = !typed(app, NAME).trim().is_empty();
    let busy = app.state.pages.saves.busy(CREATE) || app.state.pages.saves.busy(SET);
    let mut form = col()
        .child(heading(k, "Or write your own"))
        .child(gap(SPACE_3))
        .child(labelled(
            k,
            "Name",
            forms::field(app, k, NAME, "Name", "")
                .max_len(80)
                .on_submit(|app: &mut App, _| create(app))
                .build(cx)
                .w_full(),
        ))
        .child(gap(SPACE_3))
        .child(labelled(
            k,
            "Purpose",
            forms::area(app, k, PURPOSE, "Purpose", "", 3)
                .max_len(8000)
                .placeholder("What this bot is for and how it should answer")
                .build(cx)
                .w_full(),
        ))
        .child(gap(SPACE_3))
        .child(labelled(k, "Icon", picker(app, k)))
        .child(gap(SPACE_3))
        .child(row().child(create_button(k, named && !busy)));
    if let Some(error) = forms::failure(app, k, CREATE) {
        form = form.child(error.key("newbot-error"));
    }
    let mut import = col()
        .child(heading(k, "Or import a bot from a file"))
        .child(gap(SPACE_2))
        .child(words(
            "A file made by Export bot, in a bot's settings.",
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ))
        .child(gap(SPACE_2))
        .child(forms::actions(vec![
            forms::action(k, "newbot-choose", "Choose file…", Kind::Fill, false, true)
                .on_press_with(|_: &mut App, act| {
                    act.open_panel(IMPORT_PANEL, OpenOptions::new().title("Choose a bot file"))
                }),
        ]));
    if let Some(error) = forms::failure(app, k, PREVIEW) {
        import = import.child(error.key("newbot-import-error"));
    }
    let mut page = col()
        .child(gap(SPACE_5 - SPACE_2))
        .child(heading(k, "Start from a card"))
        .child(gap(SPACE_2))
        .child(cards(app, cx, k))
        .child(gap(SPACE_5))
        .child(form)
        .child(gap(SPACE_5))
        .child(import)
        .child(gap(SPACE_5));
    if let Some(over) = sheet(app, cx, k) {
        page = page.child(over);
    }
    forms::page("newbot", THREAD_W, page)
}

/// Who made a bot file, as far as the window can say.
const MADE_BY: &str = "A file you chose on this Mac. Bate cannot tell who made it.";

/// `.sheet > form`: what the file holds, before anything is made, and Import or Cancel.
fn sheet(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let (_, preview) = asked(app)?;
    let (window_w, window_h) = cx.size();
    let room = window_h - 2.0 * SPACE_4;
    let busy = app.state.pages.saves.busy(IMPORT);
    let h3 = |s: &str| {
        words(s, SIZE_UI, LEADING, k.fg)
            .weight(WEIGHT_STRONG)
            .role(Role::Heading)
    };
    let mut body = col()
        .key("newbot-import-body")
        .scroll_y()
        .shrink(1.0)
        .max_h(room - (CONTROL_H + SPACE_2 + SPACE_4))
        .pad_xy(SPACE_5, 0.0)
        .child(gap(SPACE_5))
        .child(
            words(
                format!("Import {}", preview.name),
                SIZE_TITLE,
                LEADING,
                k.fg,
            )
            .weight(WEIGHT_STRONG)
            .role(Role::Heading)
            .key("newbot-import-title"),
        )
        .child(forms::paragraph(
            k,
            "Made as a new bot, with the usual permissions and none of the old bot's answers.",
        ))
        .child(gap(SPACE_3))
        .child(h3("Made by"))
        .child(gap(SPACE_1))
        .child(forms::paragraph(k, MADE_BY))
        .child(gap(SPACE_3))
        .child(h3("What it is"))
        .child(gap(SPACE_1));
    for line in nav::facts(&preview) {
        body = body.child(
            row()
                .child(
                    words("•", SIZE_UI, LEADING, k.fg)
                        .w(SPACE_4)
                        .shrink(0.0)
                        .center(),
                )
                .child(words(line, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0)),
        );
    }
    if let Some(error) = forms::failure(app, k, IMPORT) {
        body = body.child(error.key("newbot-import-failed").pad_xy(0.0, SPACE_2));
    }
    let (fill, hover, ink) = if busy {
        (k.fill(), k.fill(), k.fg_muted)
    } else {
        (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink)
    };
    let go = controls::button(k, "newbot-import-go".to_owned(), "Import", false)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(fill)
        .justify(Justify::Center)
        .child(
            words("Import", SIZE_UI, LEADING, ink)
                .weight(500)
                .max_lines(1),
        );
    let go = if busy {
        go.disabled(true)
    } else {
        go.hover_fill(hover).on_press(import)
    };
    let cancel = controls::button(k, "newbot-import-cancel".to_owned(), "Cancel", false)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(k.tile_fill())
        .hover_fill(k.tile_fill_hover())
        .on_press(|app: &mut App| app.forms.set(ASKED, ""))
        .child(words("Cancel", SIZE_UI, LEADING, k.fg).weight(500));
    let panel = col()
        .key("newbot-import-panel")
        .role(Role::Dialog)
        .label(format!("Import {}", preview.name))
        .w_full()
        .max_w(THREAD_W)
        .max_h(room)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme))
        .on_press(|_: &mut App| {})
        .child(body)
        .child(
            row()
                .key("newbot-import-actions")
                .shrink(0.0)
                .gap(SPACE_2)
                .align(Align::Center)
                .pad_edges(weft::Edges {
                    left: SPACE_5,
                    right: SPACE_5,
                    top: SPACE_2,
                    bottom: SPACE_4,
                })
                .child(go)
                .child(cancel),
        );
    Some(
        overlay()
            .key("newbot-import-scrim")
            .enter(crate::controls::arrive())
            .exit(crate::controls::arrive())
            .placement(Placement::default().margin(0.0))
            .on_dismiss(|app: &mut App| app.forms.set(ASKED, ""))
            .size(window_w, window_h)
            .pad(SPACE_4)
            .fill(k.scrim)
            .center()
            .on_press(|app: &mut App| app.forms.set(ASKED, ""))
            .child(panel.enter(crate::controls::rise())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Bridge;
    use crate::resource::Failure;
    use crate::state::Connection;
    use crate::zone::Zone;

    fn test_app() -> App {
        let gone =
            std::env::temp_dir().join(format!("bate-newbot-test-{}.sock", std::process::id()));
        let mut app = App::new(
            Bridge::start(gone),
            Zone::Fixed(0),
            Some(crate::app::picture_now()),
            None,
        );
        app.screen = Screen::NewBot;
        app.state.connection = Connection::Connected;
        app
    }

    #[test]
    fn a_card_is_keyed_by_its_name() {
        assert_eq!(key_of("card", "Researcher"), "newbot-card-researcher");
        assert_eq!(key_of("icon", "First letter"), "newbot-icon-first-letter");
    }

    #[test]
    fn choosing_a_second_file_never_renders_stale_preview_while_loading_or_failed() {
        let mut app = test_app();
        // Preview file A succeeds, and a previous import attempt left an error.
        app.forms.set(ASKED, "/tmp/file_a.batebot");
        app.state
            .pages
            .saves
            .done(PREVIEW, json!({"name": "Bot A", "sha256": "aaa"}));
        app.state.pages.saves.failed(
            IMPORT,
            Failure {
                message: "previous import error".to_owned(),
                code: "failed".to_owned(),
            },
        );
        let (path, preview) = asked(&app).expect("file A preview shown");
        assert_eq!(path, "/tmp/file_a.batebot");
        assert_eq!(preview.name, "Bot A");

        // Cancel file A's sheet: ASKED is cleared while saves.output(PREVIEW) still holds A.
        app.forms.set(ASKED, "");
        assert!(asked(&app).is_none());

        // Choose file B: stale preview output and prior import error are cleared, preview is busy.
        chosen(&mut app, Path::new("/tmp/file_b.batebot"));
        assert!(app.state.pages.saves.busy(PREVIEW));
        assert!(app.state.pages.saves.output(PREVIEW).is_none());
        assert!(app.state.pages.saves.error(IMPORT).is_none());
        assert!(asked(&app).is_none());

        // Even if a stale output remained while busy or after a failure, asked() refuses it.
        app.state
            .pages
            .saves
            .done(PREVIEW, json!({"name": "Bot A", "sha256": "aaa"}));
        app.state.pages.saves.start(PREVIEW);
        assert!(asked(&app).is_none());
        app.state.pages.saves.failed(
            PREVIEW,
            Failure {
                message: "bad file B".to_owned(),
                code: "invalid".to_owned(),
            },
        );
        assert!(asked(&app).is_none());

        // Once file B's preview succeeds, asked() returns file B's preview.
        app.state
            .pages
            .saves
            .done(PREVIEW, json!({"name": "Bot B", "sha256": "bbb"}));
        let (path, preview) = asked(&app).expect("file B preview shown");
        assert_eq!(path, "/tmp/file_b.batebot");
        assert_eq!(preview.name, "Bot B");
    }
}
