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
//! being made goes on without the page, and gets its purpose and icon; it does not open then.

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
/// The change that makes the bot, and the one that sets its purpose and icon. They are not the
/// page's own, which are forgotten with it.
const CREATE: &str = "make-bot:create";
const SET: &str = "make-bot:set";
/// The file panel's tag.
pub const IMPORT_PANEL: &str = "newbot-import";
/// The file that was chosen, while its sheet is shown.
const ASKED: &str = "newbot:asked";

#[derive(Debug, Default)]
pub struct Page {
    making: Option<Making>,
    /// Counts the files chosen and the times the page was shown: a late answer about one file is
    /// not taken for the next one's.
    turn: u64,
}

/// A bot that is being made.
#[derive(Debug)]
struct Making {
    purpose: String,
    icon: String,
    /// Its id, once it is made.
    made: Option<String>,
    /// The page was left since: the bot does not open by itself.
    left: bool,
}

/// What the screen asks for when it is shown: nothing.
pub fn enter(app: &mut App) -> Vec<String> {
    app.newbot.turn += 1;
    if let Some(making) = &mut app.newbot.making {
        making.left = true;
    }
    app.state.pages.saves.clear(CREATE);
    Vec::new()
}

/// The read of the chosen file, and the change that imports it.
fn preview_key(app: &App) -> String {
    format!("newbot:preview:{}", app.newbot.turn)
}

fn import_key(app: &App) -> String {
    format!("newbot:import:{}", app.newbot.turn)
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
    if name.is_empty() || app.newbot.making.is_some() {
        return;
    }
    app.newbot.making = Some(Making {
        purpose: typed(app, PURPOSE).trim().to_owned(),
        icon: typed(app, ICON_KEY).trim().to_owned(),
        made: None,
        left: false,
    });
    app.run(CREATE, "create_bot", json!({"name": name}), &[]);
    // With no connection it is refused at once.
    after(app);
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
    if app.screen == Screen::NewBot
        && let Some(id) = id_in(app, &import_key(app))
    {
        opened(app, &id);
    }
    let Some(mut making) = app.newbot.making.take() else {
        return;
    };
    let here = app.screen == Screen::NewBot && !making.left;
    let step = if making.made.is_some() { SET } else { CREATE };
    if app.state.pages.saves.busy(step) {
        app.newbot.making = Some(making);
        return;
    }
    let failure = app.state.pages.saves.error(step).map(str::to_owned);
    let Some(id) = making.made.take() else {
        if failure.is_some() {
            // On the page it is said by the button.
            if !here {
                app.state.error = failure;
            }
        } else if let Some(id) = id_in(app, CREATE) {
            if making.purpose.is_empty() && making.icon.is_empty() {
                if here {
                    opened(app, &id);
                }
                return;
            }
            let fields =
                json!({"bot": id, "instructions": making.purpose, "avatar": making.icon});
            making.made = Some(id);
            app.newbot.making = Some(making);
            app.run(SET, "set_bot", fields, &[]);
        }
        return;
    };
    if here {
        opened(app, &id);
    }
    // Its purpose could not be saved: it opens all the same, and the banner says so.
    if failure.is_some() {
        app.state.error = failure;
    }
}

/// The id of the bot that the change under `key` answered with.
fn id_in(app: &App, key: &str) -> Option<String> {
    let id = app.state.pages.saves.output(key)?.pointer("/bot/id")?;
    id.as_str().map(str::to_owned)
}

/// A file was chosen for the import: what it holds is read, and shown before anything is made.
pub fn chosen(app: &mut App, path: &Path) {
    if app.screen != Screen::NewBot {
        return;
    }
    app.newbot.turn += 1;
    app.forms.set(ASKED, &path.to_string_lossy());
    let fields = json!({"path": path.to_string_lossy()});
    app.run(&preview_key(app), "preview_bot_file", fields, &[]);
}

/// The file whose sheet is open, and what the service said it holds.
fn asked(app: &App) -> Option<(String, Preview)> {
    let path = app.forms.typed(ASKED).filter(|p| !p.is_empty())?;
    // Nothing while the file is read, or when it could not be.
    let value = app.state.pages.saves.output(&preview_key(app))?;
    let preview = serde_json::from_value(value.clone()).ok()?;
    Some((path.to_owned(), preview))
}

/// Import, in the sheet: the bot is made from the file that was shown.
fn import(app: &mut App) {
    let key = import_key(app);
    if app.state.pages.saves.busy(&key) {
        return;
    }
    if let Some((path, preview)) = asked(app) {
        app.run(
            &key,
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
    let busy = app.newbot.making.is_some();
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
    if let Some(error) = forms::failure(app, k, &preview_key(app)) {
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
    let busy = app.state.pages.saves.busy(&import_key(app));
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
    let error = forms::failure(app, k, &import_key(app)).map(|why| why.key("newbot-import-failed"));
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
