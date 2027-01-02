//! Words: names and terms Bate should know when it listens, and what it hears in their place.

use crate::app::App;
use crate::dialog::{self, Ask};
use crate::forms::{self, Kind};
use crate::projects::field_block;
use crate::resource::Resource;
use crate::settings::{Section, controls_of, load_problem, loading, run_key, run_problem, small};
use crate::tokens::*;
use proto::words::{self, Word};
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Cx, El, col};

type V = El<App>;

/// The words as the service keeps them (`list_words`). They are wanted whenever the person speaks,
/// so they are not among what Settings asks for and lets go.
pub const WORDS: &str = "words";
/// What is typed in the form.
pub const WORD: &str = "settings:words:word";
pub const HEARD: &str = "settings:words:heard";
/// The button that opens the form, and the one that keeps what is in it.
pub const NEW: &str = "settings-word-new";
pub const SAVE: &str = "settings-word-save";

/// What is open of the section.
#[derive(Debug, Default)]
pub struct Page {
    form: Option<Form>,
    /// The word whose Remove was pressed once.
    removing: Option<Word>,
}

#[derive(Debug)]
struct Form {
    /// The word that is changed, none for a new one.
    was: Option<Word>,
    /// Why it was not sent.
    error: Option<String>,
}

/// A window that can hear keeps the words at hand.
pub fn watch(app: &mut App) {
    app.watch(Resource::new(
        WORDS,
        "list_words",
        json!({}),
        &["words_changed"],
    ));
}

/// The words as they were read last; none before that.
pub fn kept(app: &App) -> Vec<Word> {
    app.state.pages.get(WORDS).map(read).unwrap_or_default()
}

fn read(reply: &Value) -> Vec<Word> {
    Vec::deserialize(&reply["words"]).unwrap_or_default()
}

fn saving() -> String {
    run_key("word-save")
}

fn removing() -> String {
    run_key("word-delete")
}

/// The form goes once the service has what was in it.
pub fn close_when_saved(app: &mut App) {
    if app.settings.words.form.is_some() && app.state.pages.saves.saved(&saving()) {
        close(app);
    }
}

fn open(app: &mut App, was: Option<Word>) {
    app.state.pages.saves.clear(&saving());
    // What the last form saved is no reason to shut this one.
    app.state.pages.saves.edit(&saving());
    close(app);
    app.settings.words = Page {
        form: Some(Form { was, error: None }),
        removing: None,
    };
}

fn close(app: &mut App) {
    app.settings.words.form = None;
    app.forms.forget(WORD);
    app.forms.forget(HEARD);
}

/// Sends what is in the form, when the list can have it.
fn save(app: &mut App) {
    let Some(form) = &app.settings.words.form else {
        return;
    };
    let (word, heard) = parts(form.was.as_ref());
    let word = app.forms.value(WORD, word);
    let heard = app.forms.value(HEARD, heard);
    let error = match words::checked(word, heard, &kept(app), form.was.as_ref()) {
        Ok(new) => {
            let mut fields = json!(new);
            if let Some(was) = &form.was {
                fields["was"] = json!(was);
            }
            app.run(&saving(), "set_word", fields, &[WORDS]);
            None
        }
        Err(why) => {
            app.state.pages.saves.clear(&saving());
            Some(why)
        }
    };
    if let Some(form) = &mut app.settings.words.form {
        form.error = error;
    }
}

fn parts(word: Option<&Word>) -> (&str, &str) {
    word.map_or(("", ""), |w| {
        (&w.word, w.heard.as_deref().unwrap_or_default())
    })
}

pub fn group(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = vec![forms::paragraph(
        k,
        "Names and terms Bate should know when you dictate. If it writes one wrong, there or in a recording, say what it writes, and Bate puts the right word there. They stay on this Mac.",
    )];
    rows.extend(loading(app, k, WORDS));
    rows.extend(load_problem(app, k, WORDS));
    if let Some(reply) = app.state.pages.get(WORDS) {
        let kept = read(reply);
        let full = kept.len() >= words::MOST;
        // Over the list: under two hundred words nobody would find it.
        let new =
            small(k, NEW, "New word…", Kind::Fill, !full).on_press(|app: &mut App| open(app, None));
        rows.push(weft::row().pad_xy(0.0, SPACE_2).child(controls_of(
            app,
            k,
            &saving(),
            vec![new],
        )));
        if full {
            let full = format!(
                "These are {} words, the most Bate keeps. Remove one to add another.",
                words::MOST
            );
            rows.push(forms::note(k, &full));
        }
        rows.extend(run_problem(app, k, &removing()));
        rows.extend(kept.into_iter().map(|word| line(app, k, word)));
    }
    rows.extend(form(app, cx, k));
    forms::group(k, Section::Words.id(), Section::Words.title(), rows)
}

fn line(app: &App, k: &Tokens, word: Word) -> V {
    let (name, heard) = parts(Some(&word));
    let id = format!("{name}:{heard}");
    let button = |what: &str, label: &str, kind| {
        small(k, &format!("settings-word-{what}-{id}"), label, kind, true)
            .label(format!("{label} {name}"))
    };
    if app.settings.words.removing.as_ref() == Some(&word) {
        let no = button("keep", "Cancel", Kind::Ghost)
            .on_press(|app: &mut App| app.settings.words.removing = None);
        let yes = button("gone", "Remove", Kind::Danger).on_press({
            let word = word.clone();
            move |app: &mut App| {
                app.settings.words.removing = None;
                app.run(&removing(), "delete_word", json!(word), &[WORDS]);
            }
        });
        let asks = "Remove it? What is written already stays.";
        return forms::list_row(k, name, Some(asks), vec![no, yes]);
    }
    let edit = button("edit", "Edit", Kind::Fill).on_press({
        let word = word.clone();
        move |app: &mut App| open(app, Some(word.clone()))
    });
    let remove = button("remove", "Remove", Kind::Fill).on_press({
        let word = word.clone();
        move |app: &mut App| app.settings.words.removing = Some(word.clone())
    });
    let hint = (word.heard.as_ref()).map(|heard| format!("In place of “{heard}”"));
    forms::list_row(k, name, hint.as_deref(), vec![edit, remove])
}

fn form(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(form) = &app.settings.words.form else {
        return Vec::new();
    };
    let title = if form.was.is_some() {
        "Edit word"
    } else {
        "New word"
    };
    let (word, heard) = parts(form.was.as_ref());
    let field = |key: &str, label: &str, from: &str, example: &str| {
        forms::field(app, k, key, label, from)
            .placeholder(example)
            .on_submit(|app: &mut App, _| save(app))
            .build(cx)
            .w_full()
    };
    let body = col()
        .gap(SPACE_3)
        .child(field_block(
            k,
            "Word or name",
            WORD,
            field(WORD, "Word or name", word, "Thảo"),
            None,
        ))
        .child(field_block(
            k,
            "In place of",
            HEARD,
            field(HEARD, "In place of", heard, "Tao"),
            Some(
                "What Bate writes when it hears this wrong. Left empty, the word helps when you dictate, but changes nothing in a recording.",
            ),
        ));
    let saves = &app.state.pages.saves;
    let why = form.error.as_deref().or_else(|| saves.error(&saving()));
    let actions = weft::row()
        .gap(SPACE_2)
        .child(
            forms::action(k, "settings-word-cancel", "Cancel", Kind::Fill, false, true)
                .on_press(close),
        )
        .child(
            forms::action(
                k,
                SAVE,
                "Save",
                Kind::Primary,
                false,
                !saves.busy(&saving()),
            )
            .on_press(save),
        );
    let ask = Ask {
        key: "settings-word".to_owned(),
        title: title.to_owned(),
        body,
        error: why.map(|why| forms::error(k, why)),
        actions,
        focus: Some(WORD.to_owned()),
    };
    dialog::dialog(k, cx, ask, close).into()
}
