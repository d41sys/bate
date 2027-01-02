//! The page for making a bot (`NewBot.tsx`, ⌘N): cards that fill the form, a name, what the bot is
//! for and its icon, and a bot made from a file (`Export bot` of a bot's settings).
//!
//! Create sends `create_bot` with the name; when a purpose or an icon is set it then sends
//! `set_bot` with them, and the new bot opens. A refusal of `create_bot` shows by the button; a
//! refusal of `set_bot` is the banner's (the bot exists, and its Settings have the rest). A file
//! is read first (`preview_bot_file`): what it holds is shown in a sheet, and Import sends
//! `import_bot` with the path and the hash it was shown for.
//!
//! What is typed is kept by key (`newbot:`), so that leaving the page forgets it. A bot that is
//! being made then still gets its purpose and icon (`App::making`), and does not open by itself.

use crate::app::{App, Screen};
use crate::avatars;
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::nav::{self, Preview};
use crate::routines::labelled;
use crate::state::Bot;
use crate::tokens::*;
use crate::view::avatar;
use serde_json::json;
use std::path::Path;
use weft::{Align, Cx, El, Justify, OpenOptions, Role, Track, col, el, row};

type V = El<App>;

/// The name box, which has the focus when the page opens.
pub const NAME: &str = "newbot:name";
/// What the bot is for.
pub const PURPOSE: &str = "newbot:purpose";
/// The icon chosen: its name, or empty for the first letter.
pub const ICON_KEY: &str = "newbot:icon";
/// The change that makes the bot, and the one that sets its purpose and icon. They outlast the page.
pub const CREATE: &str = "making:create";
pub const SET: &str = "making:set";
/// The file panel's tag, the file read, and the change that imports it.
pub const IMPORT_PANEL: &str = "newbot-import";
pub const PREVIEW: &str = "newbot:preview";
pub const IMPORT: &str = "newbot:import";
/// The file that was chosen, while its sheet is shown.
const ASKED: &str = "newbot:asked";

/// A bot that is being made, and what it gets once the service has it.
#[derive(Debug)]
pub struct Making {
    purpose: String,
    icon: String,
    /// Its id, once it is made.
    bot: Option<String>,
    /// The page was left: the person is at something else.
    left: bool,
}

/// What the screen asks for when it is shown: nothing.
pub fn enter(app: &mut App) -> Vec<String> {
    // What was on its way when the page was left may have been answered since.
    app.state.unwatch("newbot:");
    if app.making.is_none() {
        app.state.pages.saves.clear(CREATE);
    }
    Vec::new()
}

/// The page is left.
pub fn leave(app: &mut App) {
    if let Some(making) = &mut app.making {
        making.left = true;
    }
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
    if name.is_empty() || app.making.is_some() {
        return;
    }
    app.making = Some(Making {
        purpose: typed(app, PURPOSE).trim().to_owned(),
        icon: typed(app, ICON_KEY).trim().to_owned(),
        bot: None,
        left: false,
    });
    let saves = &mut app.state.pages.saves;
    saves.forget_output(CREATE);
    saves.forget_output(SET);
    app.run(CREATE, "create_bot", json!({"name": name}), &[]);
}

/// The bot is made: it opens.
fn opened(app: &mut App, bot: &str) {
    app.open(bot);
    app.go(Screen::Chat);
}

/// The id of the bot a change made.
fn id_of(app: &App, key: &str) -> Option<String> {
    let id = app.state.pages.saves.output(key)?.pointer("/bot/id")?;
    id.as_str().map(str::to_owned)
}

/// What the service said since the last time. A bot that was made gets its purpose and icon; when
/// that is done, or could not be, it opens; a bot that was imported opens. Run after every line
/// taken in.
pub fn after(app: &mut App) {
    follow(app);
    if app.screen == Screen::NewBot
        && let Some(id) = id_of(app, IMPORT)
    {
        opened(app, &id);
    }
}

/// How the bot that is being made comes on.
fn follow(app: &mut App) {
    let Some(making) = &app.making else {
        return;
    };
    let (left, saves) = (making.left, &app.state.pages.saves);
    if let Some(id) = making.bot.clone() {
        let failure = saves.failure(SET).cloned();
        if failure.is_none() && saves.output(SET).is_none() {
            return;
        }
        finish(app, &id);
        // Its purpose could not be saved: it opens all the same, and the banner says so.
        if let Some(failure) = failure {
            app.state.error = Some(failure.message);
        }
    } else if let Some(failure) = saves.failure(CREATE).cloned() {
        app.making = None;
        // The line by the button went with the page.
        if left {
            app.state.error = Some(format!("New bot: {}", failure.message));
        }
    } else if let Some(id) = id_of(app, CREATE) {
        let (purpose, icon) = (making.purpose.clone(), making.icon.clone());
        if purpose.is_empty() && icon.is_empty() {
            finish(app, &id);
            return;
        }
        let fields = json!({"bot": id, "instructions": purpose, "avatar": icon});
        if let Some(making) = &mut app.making {
            making.bot = Some(id);
        }
        app.run(SET, "set_bot", fields, &[]);
    }
}

/// The bot is made, with all it gets. It opens, unless the person went on to something else.
fn finish(app: &mut App, bot: &str) {
    if app.making.take().is_some_and(|m| !m.left) {
        opened(app, bot);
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
/// start is on the current fill.
fn card(app: &App, k: &Tokens, name: &str, purpose: &str, icon: &str) -> V {
    let on = typed(app, NAME) == name && typed(app, PURPOSE) == purpose;
    let face = Bot {
        name: name.to_owned(),
        avatar: icon.to_owned(),
        ..Bot::default()
    };
    let (name_, purpose_, icon_) = (name.to_owned(), purpose.to_owned(), icon.to_owned());
    controls::button(k, key_of("card", name), name, false)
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
        )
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

/// The new bot's face; no colour is chosen yet, so a mascot is in the muted tint.
fn picker(app: &App, k: &Tokens) -> V {
    let shown = avatars::Picker {
        current: typed(app, ICON_KEY),
        name: typed(app, NAME),
        tint: k.fg_muted,
    };
    avatars::picker(
        k,
        shown,
        |name| format!("newbot-{name}"),
        |app: &mut App, picked| app.forms.set(ICON_KEY, picked),
    )
}

fn gap(h: f32) -> V {
    el().h(h).shrink(0.0)
}

/// `form button`: the one action the form is for, on the main colour; with no name yet it is grey
/// with quiet words, never dimmed.
fn create_button(k: &Tokens, enabled: bool) -> V {
    controls::action(k, "newbot-create", "Create", Kind::Primary, false, enabled).on_press(create)
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let named = !typed(app, NAME).trim().is_empty();
    let busy = app.making.is_some();
    let mut form = col()
        .child(crate::forms::heading(k, "Or write your own"))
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
        .child(crate::forms::heading(k, "Or import a bot from a file"))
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
        .child(crate::forms::heading(k, "Start from a card"))
        .child(gap(SPACE_2))
        .child(cards(app, cx, k))
        .child(gap(SPACE_5))
        .child(form)
        .child(gap(SPACE_5))
        .child(import)
        .child(gap(SPACE_5));
    if let Some(over) = sheet(app, cx, k) {
        page = page.children(over);
    }
    forms::page("newbot", THREAD_W, page)
}

/// Who made a bot file, as far as the window can say.
const MADE_BY: &str = "A file you chose on this Mac. Bate cannot tell who made it.";

/// `.sheet > form`: what the file holds, before anything is made, and Import or Cancel.
fn sheet(app: &App, cx: &Cx, k: &Tokens) -> Option<[V; 2]> {
    let (_, preview) = asked(app)?;
    let busy = app.state.pages.saves.busy(IMPORT);
    let h3 = |s: &str| {
        words(s, SIZE_UI, LEADING, k.fg)
            .weight(WEIGHT_STRONG)
            .role(Role::Heading)
    };
    let mut body = col()
        .child(forms::paragraph(
            k,
            "Made as a new bot, with the usual permissions and none of the old bot's answers.",
        ))
        .child(gap(SPACE_3));
    let said = crate::skill_link::cautions(
        k,
        "newbot-import-warnings",
        "Read these parts first",
        &preview.warnings,
    );
    if let Some(said) = said {
        body = body.child(said).child(gap(SPACE_3));
    }
    body = body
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
    if !preview.instructions_preview.is_empty() {
        body = body
            .child(gap(SPACE_3))
            .child(h3("How its instructions start"))
            .child(gap(SPACE_1))
            .child(forms::paragraph(k, &preview.instructions_preview));
    }
    let error = forms::failure(app, k, IMPORT).map(|why| why.key("newbot-import-failed"));
    let go = if busy {
        controls::busy(k, "newbot-import-go", "Import", false)
    } else {
        controls::action(k, "newbot-import-go", "Import", Kind::Primary, false, true)
            .on_press(import)
    };
    let cancel = controls::action(
        k,
        "newbot-import-cancel",
        "Cancel",
        Kind::Ghost,
        false,
        true,
    )
    .on_press(|app: &mut App| app.forms.set(ASKED, ""));
    let actions = row()
        .key("newbot-import-actions")
        .gap(SPACE_2)
        .align(Align::Center)
        .child(cancel)
        .child(go);
    let ask = crate::dialog::Ask {
        key: "newbot-import-panel".to_owned(),
        title: format!("Import {}", preview.name),
        body,
        error,
        actions,
        focus: None,
    };
    Some(crate::dialog::dialog(k, cx, ask, |app| {
        app.forms.set(ASKED, "")
    }))
}
