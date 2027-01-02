//! Saved prompts: words the person writes once and calls up with a `/` in any chat.

use crate::app::App;
use crate::dialog::{self, Ask};
use crate::forms::{self, Kind};
use crate::projects::field_block;
use crate::settings::{Section, controls_of, load_problem, loading, run_key, run_problem, small};
use crate::tokens::*;
use proto::prompts::{self, SavedPrompt};
use serde_json::{Value, json};
use weft::{Cx, El, col};

type V = El<App>;

/// The prompts as the service keeps them (`list_saved_prompts`).
pub const PROMPTS: &str = "settings:prompts";
/// What is typed in the form.
pub const NAME: &str = "settings:prompts:name";
pub const TEXT: &str = "settings:prompts:text";
/// The button that opens the form, and the one that keeps what is in it.
pub const NEW: &str = "settings-prompt-new";
pub const SAVE: &str = "settings-prompt-save";

/// What is open of the section.
#[derive(Debug, Default)]
pub struct Page {
    form: Option<Form>,
    /// The prompt whose Delete was pressed once.
    deleting: Option<String>,
}

#[derive(Debug)]
struct Form {
    /// The prompt that is changed, none for a new one.
    was: Option<SavedPrompt>,
    /// What of it is on its way.
    sent: Option<SavedPrompt>,
    /// Why it was not sent.
    error: Option<String>,
}

/// The prompts in `reply`, an answer to `list_saved_prompts`.
pub fn read(reply: Option<&Value>) -> Vec<SavedPrompt> {
    reply
        .and_then(|v| serde_json::from_value(v["prompts"].clone()).ok())
        .unwrap_or_default()
}

fn saving() -> String {
    run_key("prompt-save")
}

fn removing() -> String {
    run_key("prompt-delete")
}

/// The form goes once the service has what was in it. Written on in since, it stays, and changes
/// the prompt that was saved.
pub fn close_when_saved(app: &mut App) {
    if !app.state.pages.saves.saved(&saving()) {
        return;
    }
    let Some(form) = &mut app.settings.prompts.form else {
        return;
    };
    let Some(sent) = form.sent.take() else {
        return;
    };
    form.was = Some(sent);
    if app.forms.as_sent(NAME) && app.forms.as_sent(TEXT) {
        close(app);
    }
}

fn open(app: &mut App, was: Option<SavedPrompt>) {
    app.state.pages.saves.clear(&saving());
    // What the last form saved is no reason to shut this one.
    app.state.pages.saves.edit(&saving());
    app.forms.forget_prefix(&format!("{PROMPTS}:"));
    app.settings.prompts = Page {
        form: Some(Form {
            was,
            sent: None,
            error: None,
        }),
        deleting: None,
    };
}

fn close(app: &mut App) {
    app.settings.prompts.form = None;
    app.forms.forget_prefix(&format!("{PROMPTS}:"));
}

/// Sends what is in the form, unless its name is a command's: the service does not know those.
fn save(app: &mut App) {
    let Some(form) = &app.settings.prompts.form else {
        return;
    };
    let (name, text) = match &form.was {
        Some(was) => (was.name.as_str(), was.text.as_str()),
        None => ("", ""),
    };
    let name = prompts::name(app.forms.value(NAME, name)).and_then(|name| {
        if crate::slash::WORDS.contains(&name.as_str()) {
            return Err(format!("/{name} is a command of the chat already."));
        }
        Ok(name)
    });
    let text = app.forms.value(TEXT, text).trim().to_owned();
    let asked = match name {
        Ok(_) if text.is_empty() => Err("Write the prompt.".to_owned()),
        Ok(name) => Ok(SavedPrompt { name, text }),
        Err(why) => Err(why),
    };
    let (sent, error) = match asked {
        Ok(prompt) => {
            let mut fields = json!(prompt);
            if let Some(was) = &form.was {
                fields["was"] = json!(was.name);
            }
            app.forms.send(&[NAME, TEXT]);
            app.run(&saving(), "set_saved_prompt", fields, &[PROMPTS]);
            (Some(prompt), None)
        }
        Err(why) => {
            app.state.pages.saves.clear(&saving());
            (None, Some(why))
        }
    };
    if let Some(form) = &mut app.settings.prompts.form {
        form.sent = sent;
        form.error = error;
    }
}

pub fn group(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = vec![forms::paragraph(
        k,
        "Words you write often. In a chat, type / and the name: they go into the message box, and you send them when you are ready.",
    )];
    rows.extend(loading(app, k, PROMPTS));
    rows.extend(load_problem(app, k, PROMPTS));
    if let Some(reply) = app.state.pages.get(PROMPTS) {
        let kept = read(Some(reply));
        rows.extend(kept.iter().map(|p| line(app, k, p)));
        rows.extend(run_problem(app, k, &removing()));
        let new = small(k, NEW, "New prompt…", Kind::Fill, true)
            .on_press(|app: &mut App| open(app, None));
        rows.push(weft::row().pad_xy(0.0, SPACE_2).child(controls_of(
            app,
            k,
            &saving(),
            vec![new],
        )));
    }
    rows.extend(form(app, cx, k));
    forms::group(k, Section::Prompts.id(), Section::Prompts.title(), rows)
}

/// The first line of a prompt, for a list.
pub fn gist(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn line(app: &App, k: &Tokens, prompt: &SavedPrompt) -> V {
    let name = prompt.name.clone();
    let what = format!("/{name}");
    if app.settings.prompts.deleting.as_ref() == Some(&name) {
        let no = small(
            k,
            &format!("settings-prompt-keep-{name}"),
            "Cancel",
            Kind::Ghost,
            true,
        )
        .on_press(|app: &mut App| app.settings.prompts.deleting = None);
        let yes = small(
            k,
            &format!("settings-prompt-gone-{name}"),
            "Delete",
            Kind::Danger,
            true,
        )
        .on_press(move |app: &mut App| {
            app.settings.prompts.deleting = None;
            app.run(
                &removing(),
                "delete_saved_prompt",
                json!({"name": name}),
                &[PROMPTS],
            );
        });
        let asks = "Delete it? It cannot be brought back.";
        return forms::list_row(k, &what, Some(asks), vec![no, yes]);
    }
    let edited = prompt.clone();
    let edit = small(
        k,
        &format!("settings-prompt-edit-{name}"),
        "Edit",
        Kind::Fill,
        true,
    )
    .on_press(move |app: &mut App| open(app, Some(edited.clone())));
    let delete = small(
        k,
        &format!("settings-prompt-delete-{name}"),
        "Delete",
        Kind::Fill,
        true,
    )
    .on_press(move |app: &mut App| app.settings.prompts.deleting = Some(name.clone()));
    forms::list_row(k, &what, Some(gist(&prompt.text)), vec![edit, delete])
}

fn form(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(form) = &app.settings.prompts.form else {
        return Vec::new();
    };
    let (title, name, text) = match &form.was {
        Some(was) => ("Edit prompt", was.name.as_str(), was.text.as_str()),
        None => ("New prompt", "", ""),
    };
    let body = col()
        .gap(SPACE_3)
        .child(field_block(
            k,
            "Name",
            NAME,
            forms::field(app, k, NAME, "Name", name)
                .placeholder("customer")
                .max_len(prompts::NAME)
                .on_submit(|app: &mut App, _| save(app))
                .build(cx)
                .w_full(),
            Some("What you type after the /."),
        ))
        .child(field_block(
            k,
            "Prompt",
            TEXT,
            forms::area(app, k, TEXT, "Prompt", text, 6)
                .placeholder("Rewrite this for a customer, short and friendly: {cursor}")
                .max_len(prompts::TEXT)
                .build(cx),
            Some("Put {cursor} where you want to go on writing. Without it, that is the end."),
        ));
    let saves = &app.state.pages.saves;
    let why = form.error.as_deref().or_else(|| saves.error(&saving()));
    let actions = weft::row()
        .gap(SPACE_2)
        .child(
            forms::action(
                k,
                "settings-prompt-cancel",
                "Cancel",
                Kind::Fill,
                false,
                true,
            )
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
        key: "settings-prompt".to_owned(),
        title: title.to_owned(),
        body,
        error: why.map(|why| forms::error(k, why)),
        actions,
        focus: Some(NAME.to_owned()),
    };
    dialog::dialog(k, cx, ask, close).into()
}
