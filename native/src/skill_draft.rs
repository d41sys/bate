//! "Make a skill from this chat": the bot writes a draft aside (`draft_skill`), the person reads
//! and changes it in the sheet, and only Save adds it to the bots that are ticked (`save_skill`).

use crate::addons;
use crate::app::{App, Screen};
use crate::forms::{self, Kind};
use crate::sheet::{self, Content, Step, Who};
use crate::skills::{self, Ask};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Cx, El};

type V = El<App>;

/// What the draft is kept under; the request that stops it has the same beginning.
const KEY: &str = "skills:draft";
const STOP: &str = "skills:draft-stop";
const NAME: &str = "skills:draft:name";
const DESCRIPTION: &str = "skills:draft:description";
const TEXT: &str = "skills:draft:text";

#[derive(Debug, Default)]
pub enum Draft {
    /// No sheet is open.
    #[default]
    None,
    /// The bot writes it. `request` is the id of the `draft_skill`, which its stop names.
    Writing {
        bot: String,
        conversation: Option<String>,
        request: u64,
    },
    /// It did not come, and why.
    Failed {
        bot: String,
        conversation: Option<String>,
        why: String,
    },
    /// It is in the fields.
    Here,
}

#[derive(Deserialize)]
struct Parts {
    name: String,
    description: String,
    text: String,
}

/// The sheet opens, and the bot of the open conversation writes the draft.
pub fn begin(app: &mut App) {
    let Some(open) = app.state.open.clone() else {
        return;
    };
    if crate::talk::aside_refused(app).is_some() {
        return;
    }
    app.go(Screen::Chat);
    ask(app, open.bot.clone(), open.conversation);
    sheet::open(app, sheet::Ask::Skill(Ask::Draft { bot: open.bot }));
}

fn ask(app: &mut App, bot: String, conversation: Option<String>) {
    for field in [NAME, DESCRIPTION, TEXT] {
        app.forms.forget(field);
    }
    let mut fields = json!({"bot": bot});
    if let Some(conversation) = &conversation {
        fields["conversation"] = json!(conversation);
    }
    app.state.unwatch(KEY);
    let lines = app.state.read_now(KEY, "draft_skill", fields);
    app.skill_draft = if lines.is_empty() {
        Draft::Failed {
            bot,
            conversation,
            why: "Bate's service is not connected.".to_owned(),
        }
    } else {
        Draft::Writing {
            bot,
            conversation,
            request: app.state.last_request(),
        }
    };
    app.send_all(lines);
}

/// The sheet is gone: a draft that is still written is stopped, as it costs, and nothing of it
/// stays.
pub fn closed(app: &mut App) {
    if let Draft::Writing { bot, request, .. } = std::mem::take(&mut app.skill_draft) {
        let fields = json!({"bot": bot, "request": request});
        app.run(STOP, "stop_aside", fields, &[]);
    }
    app.state.unwatch(KEY);
    for field in [NAME, DESCRIPTION, TEXT] {
        app.forms.forget(field);
    }
}

/// The draft has come, or was refused, or the connection took it.
pub fn took_in(app: &mut App, act: &mut Act) {
    if !matches!(app.skill_draft, Draft::Writing { .. }) {
        return;
    }
    let pages = &app.state.pages;
    let why = match (pages.value::<Parts>(KEY), pages.error(KEY)) {
        (Some(parts), _) => {
            if let (Draft::Writing { bot, .. }, Some(sheet)) =
                (&app.skill_draft, &mut app.addons.sheet)
            {
                sheet.ticked = vec![bot.clone()];
            }
            app.forms.set(NAME, &parts.name);
            app.forms.set(DESCRIPTION, &parts.description);
            app.forms.set(TEXT, &parts.text);
            // It is read from its start.
            act.set_caret(TEXT, 0);
            app.skill_draft = Draft::Here;
            return;
        }
        (None, Some(why)) if !pages.lost(KEY) => why.to_owned(),
        (None, None) if pages.awaits(KEY) => return,
        _ => "The connection was lost before the draft came.".to_owned(),
    };
    if let Draft::Writing {
        bot, conversation, ..
    } = std::mem::take(&mut app.skill_draft)
    {
        app.skill_draft = Draft::Failed {
            bot,
            conversation,
            why,
        };
    }
}

fn again(app: &mut App) {
    if let Draft::Failed {
        bot, conversation, ..
    } = std::mem::take(&mut app.skill_draft)
    {
        ask(app, bot, conversation);
    }
}

pub fn sheet(app: &App, cx: &Cx, k: &Tokens, bot: &str) -> Content {
    let value = |key: &str| app.forms.value(key, "").trim().to_owned();
    let (name, description, text) = (value(NAME), value(DESCRIPTION), value(TEXT));
    let here = matches!(app.skill_draft, Draft::Here);
    let fields: Vec<(f32, f32, V)> = match &app.skill_draft {
        Draft::Writing { .. } | Draft::None => vec![(
            SPACE_3,
            SPACE_3,
            crate::view::working(cx, k, "Writing the draft…"),
        )],
        Draft::Failed { why, .. } => vec![
            (SPACE_3, SPACE_2, forms::error(k, why)),
            (
                SPACE_0,
                SPACE_3,
                forms::actions(vec![
                    forms::action(k, "skill-draft-again", "Try again", Kind::Fill, true, true)
                        .on_press(again),
                ]),
            ),
        ],
        Draft::Here => [
            (
                "Name",
                forms::field(app, k, NAME, "Name", "")
                    .placeholder("weekly-report")
                    .max_len(64),
            ),
            (
                "When to use it",
                forms::area(app, k, DESCRIPTION, "When to use it", "", 2).max_len(1024),
            ),
            (
                "Instructions",
                forms::area(app, k, TEXT, "Instructions", "", 12),
            ),
        ]
        .into_iter()
        .map(|(label, field)| {
            let field = crate::routines::labelled(k, label, field.build(cx).w_full());
            (SPACE_3, SPACE_0, field)
        })
        .collect(),
    };
    Content {
        title: "Make a skill from this chat".to_owned(),
        about: Some(
            "A skill tells a bot how to do a job again. Read the draft and change what is wrong. Nothing is saved before you press Save."
                .to_owned(),
        ),
        maker: None,
        author: None,
        facts: Vec::new(),
        may: Vec::new(),
        agree: None,
        fields,
        who: here.then(|| Who {
            legend: "Save for",
            items: skills::bots(app),
            ticked: vec![bot.to_owned()],
            optional: false,
        }),
        action: "Save".to_owned(),
        danger: false,
        status: None,
        blocked: None,
        ready: here && ![&name, &description, &text].iter().any(|part| part.is_empty()),
        steps: Box::new(move |ids, _| {
            (ids.iter())
                .map(|bot| Step {
                    who: bot.clone(),
                    what: None,
                    command: "save_skill",
                    fields: json!({
                        "bot": bot, "name": name, "description": description, "text": text,
                    }),
                    then: vec![addons::list_key("skills", bot)],
                })
                .collect()
        }),
    }
}
