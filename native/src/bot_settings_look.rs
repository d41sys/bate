//! The first groups of a bot's Settings: Pause, The bot (name, instructions, icon, tool rounds,
//! colour) and Check (`Settings.tsx`, `Avatar.tsx`, `check.ts`).

use crate::app::App;
use crate::avatars;
use crate::bot_settings_rows::{Ctx, Hint, Place, key, row_of, run, saved_by};
use crate::controls;
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use crate::view::parse_color;
use serde_json::{Value, json};
use weft::{Edges, El, el, row};

type V = El<App>;

/// The most characters of a bot's name, and of its instructions (the page's `maxLength`).
const NAME_MAX: usize = 80;
const INSTRUCTIONS_MAX: usize = 8000;
/// What a turn's tool rounds may be set to (the page's `min` and `max`).
const ROUNDS: std::ops::RangeInclusive<u32> = 1..=1000;
/// The most characters of what a bot does, as the service takes it.
const ABOUT_MAX: usize = 200;

/// `Pause`: one switch's worth of words and one button.
pub fn pause(cx: Ctx<'_>) -> V {
    let (id, paused) = (cx.bot.id.clone(), cx.bot.paused);
    let button = controls::small(
        cx.k,
        cx.key("paused"),
        if paused { "Resume" } else { "Pause" },
        if paused { "Resume" } else { "Pause" },
        false,
    )
    .on_press(move |app: &mut App| {
        run(
            app,
            &id,
            "paused",
            "set_paused",
            json!({"bot": id, "paused": !paused}),
        )
    });
    forms::group(
        cx.k,
        "pause",
        "Pause",
        vec![
            row_of(cx, if paused { "Paused" } else { "Pause this bot" })
                .hint("Stops its turn, skips its routines and holds the messages other bots send it. It takes no message from you until you resume.")
                .saved("paused")
                .failing("paused")
                .control(button),
        ],
    )
}

/// The fields of the form of The bot.
pub const LOOK_FIELDS: [&str; 6] = ["name", "instructions", "about", "avatar", "color", "rounds"];

/// What the form of The bot holds: what is typed, else what the service has.
struct Look {
    name: String,
    instructions: String,
    about: String,
    avatar: String,
    color: String,
    rounds: String,
}

fn look(app: &App, bot: &Bot) -> Look {
    let own = |name: &str, saved: &str| app.forms.value(&key(&bot.id, name), saved).to_owned();
    Look {
        name: own("name", &bot.name),
        instructions: own("instructions", &bot.instructions),
        about: own("about", &bot.about),
        avatar: own("avatar", &bot.avatar),
        color: own("color", &bot.color),
        rounds: own("rounds", &bot.step_limit.to_string()),
    }
}

/// `#rrggbb` as the service keeps it, from what was typed: with or without the `#`, any case.
/// Empty is no colour; `None` is not a colour.
pub fn color_of(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(String::new());
    }
    let digits = typed.strip_prefix('#').unwrap_or(typed);
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", digits.to_ascii_lowercase()))
}

impl Look {
    /// The fields of `set_bot`, when the form is valid (the page's `required`, `maxLength`, `min` and
    /// `max`).
    fn fields(&self, id: &str) -> Option<Value> {
        let rounds: u32 = self.rounds.parse().ok().filter(|n| ROUNDS.contains(n))?;
        if self.name.is_empty() || self.name.chars().count() > NAME_MAX {
            return None;
        }
        Some(json!({
            "bot": id, "name": self.name, "instructions": self.instructions, "about": self.about,
            "avatar": self.avatar, "color": color_of(&self.color)?, "stepLimit": rounds,
        }))
    }
}

/// The form's Save (or Enter in a field).
fn save(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let fields = look(app, &bot).fields(&bot.id);
    if let Some(fields) = fields {
        let sent = LOOK_FIELDS.map(|name| key(&bot.id, name));
        app.forms.send(&sent.each_ref().map(String::as_str));
        run(app, &bot.id, "look", "set_bot", fields);
    }
}

/// `Colour`: a well that shows the colour, the box its `#rrggbb` is typed in, and No colour.
fn colour(cx: Ctx<'_>, current: &str) -> V {
    let k = cx.k;
    let shown = color_of(current)
        .filter(|c| !c.is_empty())
        .and_then(|c| parse_color(&c))
        .unwrap_or(k.fg_muted);
    // `input[type=color]`: twice a control wide, its colour inset by a space.
    let well = row()
        .size(CONTROL_H * 2.0, CONTROL_H)
        .shrink(0.0)
        .pad(SPACE_1)
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .key(cx.key("swatch"))
        .child(el().w_full().h_full().radius(RADIUS_S).fill(shown));
    let id = cx.bot.id.clone();
    let hex = forms::field(
        cx.app,
        k,
        &cx.key("color"),
        "Colour as #rrggbb",
        &cx.bot.color,
    )
    .placeholder("#rrggbb")
    .max_len(7)
    .on_submit(|app: &mut App, _| save(app))
    .build(cx.ui)
    .w(CONTROL_W_SHORT);
    let mut line = row()
        .gap(SPACE_2)
        .align(weft::Align::Center)
        .child(well)
        .child(hex);
    if !current.is_empty() {
        let color_key = cx.key("color");
        line = line.child(
            controls::small(k, cx.key("no-colour"), "No colour", "No colour", false)
                .h(FIELD_H)
                .on_press(move |app: &mut App| {
                    app.state.pages.saves.edit(&key(&id, "look"));
                    app.forms.set(&color_key, "");
                }),
        );
    }
    line
}

/// The bot's face: a mascot, the first letter of its name or an icon.
fn picker(cx: Ctx<'_>, look: &Look) -> V {
    let tint = color_of(&look.color)
        .and_then(|c| parse_color(&c))
        .unwrap_or(cx.k.fg_muted);
    let shown = avatars::Picker {
        current: &look.avatar,
        name: &look.name,
        tint,
    };
    let id = cx.bot.id.clone();
    avatars::picker(
        cx.k,
        shown,
        |name| cx.key(name),
        move |app: &mut App, picked| {
            app.state.pages.saves.edit(&key(&id, "look"));
            app.forms.set(&key(&id, "avatar"), picked);
        },
    )
}

/// `The bot`: a form of its name, instructions, icon, tool rounds and colour, and Save.
pub fn the_bot(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let look = look(cx.app, cx.bot);
    let valid = look.fields(&cx.bot.id).is_some();
    let name = forms::field(cx.app, k, &cx.key("name"), "Name", &cx.bot.name)
        .max_len(NAME_MAX)
        .on_submit(|app: &mut App, _| save(app))
        .build(cx.ui);
    let instructions = forms::area(
        cx.app,
        k,
        &cx.key("instructions"),
        "Instructions",
        &cx.bot.instructions,
        6,
    )
    .placeholder("What this bot is for and how it should answer")
    .max_len(INSTRUCTIONS_MAX)
    .build(cx.ui);
    let about = forms::field(
        cx.app,
        k,
        &cx.key("about"),
        "What this bot does, shown to other bots",
        &cx.bot.about,
    )
    .max_len(ABOUT_MAX)
    .on_submit(|app: &mut App, _| save(app))
    .build(cx.ui)
    .w_full();
    let rounds = forms::number(
        cx.app,
        k,
        &cx.key("rounds"),
        "Tool rounds per turn",
        &cx.bot.step_limit.to_string(),
    )
    .on_submit(|app: &mut App, _| save(app))
    .build(cx.ui)
    .w(CONTROL_W_SHORT);
    let mut buttons = vec![
        forms::action(k, cx.key("save"), "Save", Kind::Primary, false, valid)
            .on_press(|app: &mut App| save(app)),
    ];
    if let Some(saved) = saved_by(cx, "look") {
        buttons.push(saved);
    }
    if let Some(failure) = forms::failure(cx.app, k, &cx.key("look")) {
        buttons.push(failure);
    }
    let mut rows = vec![
        row_of(cx, "Name").place(Place::Field).control(name),
        row_of(cx, "Instructions")
            .place(Place::Under)
            .control(instructions),
        row()
            .child(crate::bot_versions::open(cx))
            .pad_edges(Edges {
                bottom: SPACE_2,
                ..Edges::default()
            }),
        row_of(cx, "What this bot does, shown to other bots")
            .hint("One line. Bots that may ask it read this to pick the right one; left empty, they are told only its name.")
            .place(Place::Under)
            .control(about),
        row_of(cx, "Icon")
            .place(Place::Under)
            .control(picker(cx, &look)),
        row_of(cx, "Tool rounds per turn")
            .hint("A turn stops after this many; the chat then offers Continue.")
            .control(rounds),
        row_of(cx, "Colour").control(colour(cx, &look.color)),
        forms::actions(buttons).pad_xy(0.0, SPACE_2),
    ];
    if let Some(sheet) = crate::bot_versions::sheet_of(cx) {
        rows.extend(sheet);
    }
    forms::group(k, "bot", "The bot", rows)
}

/// The value of the check's choice for what the bot has: `off`, `own`, `model:<name>` or
/// `bot:<id>`.
pub fn check_value(bot: &Bot) -> String {
    match bot.check.as_str() {
        "model" => format!("model:{}", bot.check_model),
        "bot" => format!("bot:{}", bot.check_bot),
        other => other.to_owned(),
    }
}

/// The fields of `set_bot` for a value of the check's choice.
pub fn check_fields(value: &str) -> Value {
    if let Some(model) = value.strip_prefix("model:") {
        json!({"check": "model", "checkModel": model})
    } else if let Some(bot) = value.strip_prefix("bot:") {
        json!({"check": "bot", "checkBot": bot})
    } else {
        json!({"check": value})
    }
}

/// `Check`: what reads the bot's answers once more before a turn ends.
pub fn check(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let bot = cx.bot;
    if bot.agent.is_some() {
        return forms::group(
            k,
            "check",
            "Check",
            vec![forms::note(
                k,
                "This bot runs on an installed agent, which runs its own loop: its answers are not checked.",
            )],
        );
    }
    let mut options: Vec<(String, String)> = vec![
        ("off".into(), "Off".into()),
        (
            "own".into(),
            match &bot.model {
                Some(model) if !model.is_empty() => format!("Its own model ({model})"),
                _ => "Its own model".into(),
            },
        ),
    ];
    let mut models: Vec<&str> = cx.app.state.models.iter().map(String::as_str).collect();
    if bot.check == "model" && !models.contains(&bot.check_model.as_str()) {
        models.push(&bot.check_model);
    }
    for model in models {
        options.push((format!("model:{model}"), format!("Model {model}")));
    }
    // The other bots of its project that run on the engine and can check.
    let mates = cx.app.state.bots.iter().filter(|b| {
        b.id != bot.id && b.agent.is_none() && bot.project.is_some() && b.project == bot.project
    });
    let mut checking_bot_listed = false;
    for mate in mates {
        checking_bot_listed |= bot.check == "bot" && mate.id == bot.check_bot;
        options.push((format!("bot:{}", mate.id), format!("Bot {}", mate.name)));
    }
    if bot.check == "bot" && !checking_bot_listed {
        options.push((
            format!("bot:{}", bot.check_bot),
            "A bot that cannot check".into(),
        ));
    }
    let shown: Vec<(&str, &str)> = options
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    let id = bot.id.clone();
    let choice = cx.select(
        "check",
        "Check answers before the turn ends",
        &shown,
        &check_value(bot),
        move |app, value| {
            let mut fields = check_fields(value);
            fields["bot"] = json!(id);
            run(app, &id, "check", "set_bot", fields);
        },
    );
    let error = match &bot.check_broken {
        Some(broken) if !broken.is_empty() => Some(format!("Not checked: {broken}. Choose again.")),
        _ => cx.failure("check"),
    };
    forms::group(
        k,
        "check",
        "Check",
        vec![
            row_of(cx, "Check answers before the turn ends")
                .hint(Hint::Plain("After a reply that used tools or is long, a model reads it once more, with no tools. If it finds something wrong, the bot works on it again (checked twice at most). It uses this bot's tokens; routines and other bots' messages are not checked.".into()))
                .saved("check")
                .error(error)
                .control(choice),
        ],
    )
}

/// `Fallback`: optional backup model used when the primary model hits rate limits, quota, or
/// server errors.
pub fn fallback(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let bot = cx.bot;
    if bot.agent.is_some() {
        return None;
    }
    let current = bot.fallback_model.as_deref().unwrap_or("");
    let mut options: Vec<(String, String)> = vec![(String::new(), "None".into())];
    let mut models: Vec<&str> = cx.app.state.models.iter().map(String::as_str).collect();
    if !current.is_empty() && !models.contains(&current) {
        models.push(current);
    }
    for model in models {
        options.push((model.to_owned(), model.to_owned()));
    }
    let shown: Vec<(&str, &str)> = options
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    let id = bot.id.clone();
    let choice = cx.select(
        "fallback",
        "Fallback model",
        &shown,
        current,
        move |app, value| {
            run(
                app,
                &id,
                "fallback",
                "set_bot",
                json!({"bot": id, "fallbackModel": value}),
            );
        },
    );
    Some(forms::group(
        k,
        "fallback",
        "Fallback",
        vec![
            row_of(cx, "Fallback model")
                .hint(Hint::Plain(
                    "Used for the rest of a turn when the bot's model hits a rate limit, quota, or server error.".into(),
                ))
                .saved("fallback")
                .error(cx.failure("fallback"))
                .control(choice),
        ],
    ))
}
