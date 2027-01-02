//! The chips of the header and of the message box, the lists they open (`Conversations.tsx`,
//! `Model.tsx`, `.popover`), and what is attached to the next message (`.attached`).
//!
//! A list is an `overlay()` anchored to its chip: weft puts it against the chip, flips it when
//! the room is short, closes it on Escape and on a press outside, and moves the focus into it.

use crate::app::{App, MODEL_SEARCH, Popover, RENAME};
use crate::attach;
use crate::controls::{self, Tip, words};
use crate::conversations::{self, Conversation};
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::models::EFFORTS;
use crate::state::{Change, ExportFormat};
use crate::tokens::*;
use weft::{
    Align, Cross, Cx, El, Justify, Placement, Role, Side, Span, col, el, overlay, rich, row, span,
    text, text_field, wrap_row,
};

type V = El<App>;

/// A list's longest height, as a share of the window's: `max-height: 40vh`.
const TALL: f32 = 0.4;

/// `button.small.chip`: words and a chevron. In the header (`lined`) its words are in the
/// text's colour, so that it reads as something to press; in the message box they are quiet.
pub(crate) fn chip(
    k: &Tokens,
    key: &str,
    label: String,
    words: &str,
    height: f32,
    lined: bool,
) -> V {
    let ink = if lined { k.fg } else { k.fg_muted };
    controls::button(k, key.to_owned(), &label, false)
        .h(height)
        .max_w(CHIP_W)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_1)
        .hover_fill(k.bg_hover)
        .child(
            text(words)
                .max_lines(1)
                // A long title is cut short on the chip.
                .tooltip_when_cut()
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .weight(500)
                .color(ink)
                .shrink(1.0),
        )
        .child(sign(Glyph::ChevronDown, SIZE_SMALL, k.fg_muted).shrink(0.0))
}

/// The chip of the header: the conversation shown, and, pressed, the list of them. None while the
/// conversation is not known.
pub fn conversation_chip(app: &App, k: &Tokens) -> Option<V> {
    let open = app.state.open.as_ref()?;
    let shown = open.conversation.as_deref()?;
    let name = app
        .state
        .conversations
        .iter()
        .find(|c| c.id == shown)
        .map_or("…", conversations::label);
    Some(chip(
        k,
        "conversation-chip",
        format!("Conversation: {name}. Choose another"),
        name,
        CONTROL_H_SMALL,
        true,
    ))
}

/// The chip of the message box: the model the conversation runs on, and, pressed, the list of them.
pub fn model_chip(app: &App, k: &Tokens) -> V {
    let on = app.shown_model();
    let offered = app.bot().and_then(crate::state::Bot::offered);
    // An installed agent's model and level by its own names.
    let model = offered.map_or(on.model, |o| named(&o.models, on.model));
    let effort = offered.map_or(on.effort, |o| named(&o.efforts, on.effort));
    let lacks = |what: &str| on.lacks.iter().any(|l| l == what);
    let (whose, others) = if on.own {
        ("This conversation", "The bot's other conversations")
    } else {
        ("This bot", "Other bots")
    };
    // A bot whose model takes no tools only talks; say so where the model is chosen.
    let (mark, why) = if lacks("tools") {
        (
            Some("Chat only"),
            "This model takes no tools, so the bot can only chat. Choose another model.",
        )
    } else if lacks("images") {
        (
            Some("No pictures"),
            "This model takes no pictures. Choose another model to show it some.",
        )
    } else {
        (None, "")
    };
    let tip = if mark.is_some() {
        why.to_owned()
    } else if model.is_empty() {
        "App default: this bot has no model of its own".to_owned()
    } else if offered.is_none() && app.bot().is_some_and(crate::first_run::runs_agent) {
        // Whether the agent takes the name is not known here.
        format!("Bate asks this bot's agent for {model}. Other bots keep their own.")
    } else if effort.is_empty() {
        format!("{whose} uses {model}. {others} keep their own.")
    } else {
        format!("{whose} uses {model}, thinking {effort}. {others} keep their own.")
    };
    let which = if model.is_empty() {
        "app default"
    } else {
        model
    };
    let mut label = format!(
        "Model: {which}. {}",
        if model.is_empty() {
            "App default"
        } else {
            whose
        }
    );
    let mut shown = if model.is_empty() {
        "App default".to_owned()
    } else {
        model.to_owned()
    };
    if let Some(mark) = mark {
        label = format!("{label}. {why}");
        shown = format!("{mark} · {shown}");
    }
    chip(k, "model-chip", label, &shown, FIELD_H, false).tip(tip)
}

/// The name an installed agent gives `value`.
fn named<'a>(choices: &'a [proto::Choice], value: &'a str) -> &'a str {
    let choice = choices.iter().find(|c| c.value == value);
    choice.map_or(value, |c| c.name.as_str())
}

/// The list or menu that is open, as an overlay against what opened it. Where it is written does
/// not matter: weft draws it over everything.
pub fn open_list(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let tall = cx.size().1 * TALL;
    match app.popover? {
        Popover::Conversations => Some(conversations_list(app, k, tall)),
        Popover::Model => Some(model_list(app, cx, k, tall)),
        Popover::Context => Some(crate::talk::context_popover(app, k)),
        Popover::Export => Some(export_popover(app, k)),
        Popover::Parts => crate::bot_settings::parts_list(app, cx, k),
    }
}

/// `.popover`: the raised box a chip's list is in, put against the chip `anchor` on `side` with
/// `gap` between them, and lined up with the chip's end. It closes on Escape and on a press
/// outside it.
pub(crate) fn popover(k: &Tokens, key: &str, label: &str, anchor: &str, side: Side, gap: f32) -> V {
    overlay()
        .key(key.to_owned())
        .role(Role::Dialog)
        .label(label)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .anchor(anchor)
        .placement(Placement::default().side(side).cross(Cross::End).gap(gap))
        .on_dismiss(|app: &mut App| app.close_popover())
        .hover_group()
        .w(POPOVER_W)
        .gap(SPACE_2)
        .pad(SPACE_2)
        .fill(k.bg_raised)
        // The corner of a row, and the room round it.
        .radius(RADIUS_BUBBLE)
        .shadows(edge(k.scheme))
}

/// `.row.plain`: a line of a list that is pressed. The one in use has a ✓, not a fill.
pub(crate) fn pick_row(k: &Tokens, key: String, label: &str) -> V {
    controls::button(k, key, label, false)
        .w_full()
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .gap(SPACE_2)
        .justify(Justify::SpaceBetween)
        .hover_fill(k.bg_hover)
}

// ---- The model ----

fn model_list(app: &App, cx: &Cx, k: &Tokens, tall: f32) -> V {
    let bot = app.bot();
    let on = app.shown_model();
    let (model, effort) = (on.model.to_owned(), on.effort.to_owned());
    let offered = bot.and_then(crate::state::Bot::offered);
    let choices = app.model_choices();
    let query = app.model_query.trim().to_owned();
    let line = |m: &str, label: String| {
        let current = m == model;
        let pick = m.to_owned();
        let key = if m.is_empty() {
            "model-default".to_owned()
        } else {
            format!("model-{m}")
        };
        let mut r = pick_row(k, key, &label)
            .on_press(move |app: &mut App| app.pick_model(&pick))
            .child(
                text(label)
                    .max_lines(1)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg)
                    .w(0.0)
                    .grow(1.0),
            );
        if current {
            r = r.child(sign(Glyph::Check, ICON, k.fg_muted).shrink(0.0));
        }
        r
    };
    let mut rows = col().key("models").role(Role::List).label("Models");
    if offered.is_none() && app.bot().is_some_and(crate::first_run::runs_agent) {
        rows = rows.child(
            text("This bot's agent takes only model names it knows.")
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted)
                .pad_xy(SPACE_3, SPACE_1),
        );
    }
    // An agent's list has its own default.
    if query.is_empty() && offered.is_none() && model.is_empty() {
        rows = rows.child(line("", "App default".to_owned()));
    }
    for m in &choices.models {
        let label = offered.map_or(m.as_str(), |o| named(&o.models, m));
        rows = rows.child(line(m, label.to_owned()));
    }
    if let Some(typed) = &choices.typed {
        rows = rows.child(line(typed, format!("Use “{typed}”")));
    }
    let mut list = popover(
        k,
        "model-popover",
        "Model and thinking for this conversation",
        "model-chip",
        Side::Top,
        SPACE_2,
    )
    .initial_focus(MODEL_SEARCH)
    .child(
        text_field(MODEL_SEARCH)
            .label("Search models")
            .value(&app.model_query)
            .placeholder(if offered.is_none() && app.state.models.is_empty() {
                "Search, or type a model's name"
            } else {
                "Search models"
            })
            .on_change(|app: &mut App, _, new| app.model_query = new.to_owned())
            .on_submit(|app: &mut App, _| app.pick_first_model())
            .h(FIELD_H)
            .pad_xy(SPACE_3, 0.0)
            .radius(RADIUS_M)
            .fill(k.bg_field)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg)
            // A search field says it is written in by its caret.
            .focus_ring(weft::Color::TRANSPARENT),
    )
    .child(words(whose_model(on.own), SIZE_SMALL, LEADING_SMALL, k.fg_muted).pad_xy(SPACE_3, 0.0))
    .child(col().scroll_y().max_h(tall).shrink(0.0).child(rows));
    if !query.is_empty() && choices.models.is_empty() && choices.typed.is_none() {
        list = list.child(words("No model matches.", SIZE_UI, LEADING, k.fg_muted));
    }
    let efforts: Vec<(&str, &str)> = match offered {
        Some(offered) => (offered.efforts.iter())
            .map(|e| (e.value.as_str(), e.name.as_str()))
            .collect(),
        None => std::iter::once(("", "default"))
            .chain(EFFORTS.iter().map(|&e| (e, e)))
            .collect(),
    };
    // A model without thinking levels has nothing to choose here.
    if !efforts.is_empty() {
        let mut thinking = forms::select(
            app,
            cx,
            "effort",
            "Thinking",
            &efforts,
            &effort,
            |app, value| app.pick_effort(value),
        );
        if model.is_empty() {
            thinking = thinking.disabled(true).opacity(0.5);
        }
        list = list.child(
            row()
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .gap(SPACE_2)
                .pad_xy(SPACE_3, 0.0)
                .child(words("Thinking", SIZE_UI, LEADING, k.fg))
                .child(thinking),
        );
        if model.is_empty() {
            list = list.child(
                text("Choose a model first: the thinking effort is set with it.")
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg_muted)
                    .pad_xy(SPACE_3, 0.0),
            );
        }
    }
    if offered.is_none()
        && let Some(why) = &app.state.models_error
    {
        list = list.child(
            col()
                .gap(SPACE_1)
                .pad_xy(SPACE_3, 0.0)
                .child(words(
                    format!("The model list could not be read: {why}"),
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.danger,
                ))
                .child(
                    controls::small(
                        k,
                        "models-again".to_owned(),
                        "Try again",
                        "Try again",
                        false,
                    )
                    .on_press(|app: &mut App| app.reload_models()),
                ),
        );
    }
    // What is picked above is for this conversation; these lines are about the bot's.
    if on.own {
        let bots = bot.map(crate::state::Bot::chosen_model).unwrap_or_default();
        let bots = match offered.map_or(bots, |o| named(&o.models, bots)) {
            "" => "App default",
            model => model,
        };
        list = list.child(
            col()
                .child(
                    foot_row(k, "model-bots", "Use the bot's model", bots, false)
                        .on_press(|app: &mut App| app.pick_model("")),
                )
                .child(
                    foot_row(k, "model-to-bot", "Make it the bot's model", "", false)
                        .describe("Every conversation without a model of its own uses it then")
                        .on_press(App::make_bots_model),
                ),
        );
    } else if offered.is_none() && !model.is_empty() {
        list = list.child(
            foot_row(
                k,
                "model-default",
                "Back to the app default",
                "For the bot",
                false,
            )
            .on_press(App::clear_bots_model),
        );
    }
    list
}

fn whose_model(own: bool) -> &'static str {
    if own {
        "This conversation's model"
    } else {
        "The bot's model"
    }
}

// ---- The conversations ----

fn conversations_list(app: &App, k: &Tokens, tall: f32) -> V {
    let state = &app.state;
    let shown = state
        .open
        .as_ref()
        .and_then(|o| o.conversation.clone())
        .unwrap_or_default();
    let mut rows = col()
        .key("talks")
        .role(Role::List)
        .label("Conversations")
        .scroll_y()
        .max_h(tall)
        .shrink(0.0);
    for c in conversations::listed(&state.conversations, &shown, app.archived) {
        rows = rows.child(talk(app, k, c, &shown));
    }
    // Escape puts away the actions of a row first, then the list (the list's own dismissal).
    let mut list = popover(
        k,
        "conversations-popover",
        "Conversations of this bot",
        "conversation-chip",
        Side::Bottom,
        SPACE_1,
    )
    .on_key(|app: &mut App, ev| ev.key == "Escape" && app.acting.take().is_some())
    .child(rows);
    let mut archive = crate::archive::lines(app, k);
    if state.conversations.iter().any(|c| c.archived) {
        archive.insert(0, archived_switch(app, k));
    }
    if !archive.is_empty() {
        list = list.child(col().shrink(0.0).children(archive));
    }
    // Lines part what starts a conversation, what is done with the one shown, and what it holds.
    let mut foot = col()
        .child(el().h(SPACE_1).shrink(0.0))
        .child(
            foot_row(k, "foot-new", "New conversation", "", false)
                .on_press(|app: &mut App| closing(app, App::new_conversation)),
        )
        .child(
            foot_row(
                k,
                "foot-new-ephemeral",
                "New temporary conversation",
                "Gone in 24 h",
                false,
            )
            .describe("Off the record: expires after 24 h unless you keep it")
            .on_press(|app: &mut App| closing(app, App::new_ephemeral_conversation)),
        )
        .child(el().h(SPACE_1).shrink(0.0))
        .child(
            foot_row(k, "foot-find", "Find in chat", "", false).on_press_with(
                |app: &mut App, act| {
                    app.close_popover();
                    crate::talk::open_find(app, act);
                },
            ),
        )
        .child(
            foot_row(k, "foot-export", "Export chat", "", false)
                .on_press(|app: &mut App| app.toggle(Popover::Export)),
        )
        .child(
            foot_row(k, "foot-changes", "Show changes", "Files", false)
                .describe("What the bot changed in its folder, as a diff to comment on")
                .on_press(|app: &mut App| {
                    closing(app, |app| {
                        crate::pane::close(app);
                        crate::changes::show(app)
                    })
                }),
        )
        .child(
            foot_row(k, "foot-filmstrip", "Step filmstrip", "Screenshots", false)
                .describe("Visual audit screenshots captured during browser or desktop steps")
                .on_press(|app: &mut App| closing(app, crate::filmstrip::toggle_open)),
        );
    if app
        .bot()
        .is_some_and(|b| b.agent.as_ref().is_none_or(Vec::is_empty))
    {
        foot = foot
            .child(el().h(SPACE_1).shrink(0.0))
            .child(
                foot_row(k, "foot-context", "Context breakdown", "What fills it", false)
                    .describe("Inspect how much context system, memory, skills and history use")
                    .on_press(|app: &mut App| app.toggle(Popover::Context)),
            )
            .child({
                let busy = !app.free();
                let row = foot_row(k, "foot-compact", "Compact this conversation", "Makes room", busy)
                    .describe("Have the bot go on from a summary of the older messages, to make room in what it can hold; the chat here stays whole");
                if busy {
                    row
                } else {
                    row.on_press(|app: &mut App| closing(app, App::compact))
                }
            });
    }
    list.child(foot)
}

/// Popover for choosing `export_chat` options (`format`, `includeTools`, `includeThinking`).
fn export_popover(app: &App, k: &Tokens) -> V {
    let opts = app.export_options;
    let formats = [
        ExportFormat::Markdown,
        ExportFormat::Json,
        ExportFormat::Pdf,
    ];
    let format = controls::segments(
        k,
        weft_kit::Segmented::new(
            "export-format",
            "Export format",
            ["Markdown", "JSON", "PDF"],
        )
        .selected(formats.iter().position(|&f| f == opts.format))
        .on_select(move |app: &mut App, _, at| app.export_options.format = formats[at]),
    );
    let toggle_row = |key: &str, label: &str, checked: bool, on_press: fn(&mut App)| {
        controls::button(k, key.to_owned(), label, false)
            .role(Role::Checkbox)
            .checked(checked)
            .w_full()
            .h(CONTROL_H)
            .pad_xy(SPACE_2, 0.0)
            .justify(Justify::SpaceBetween)
            .hover_fill(k.bg_hover)
            .on_press(on_press)
            .child(words(label, SIZE_UI, LEADING, k.fg))
            .child(crate::sheet::checkbox(k, checked))
    };

    popover(
        k,
        "export-popover",
        "Export conversation options",
        "conversation-chip",
        Side::Bottom,
        SPACE_1,
    )
    .pad(SPACE_3)
    .child(words("Export conversation", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
    .child(format)
    .child(toggle_row(
        "export-include-tools",
        "Include tool calls",
        opts.include_tools,
        |app| app.export_options.include_tools = !app.export_options.include_tools,
    ))
    .child(toggle_row(
        "export-include-thinking",
        "Include thinking",
        opts.include_thinking,
        |app| app.export_options.include_thinking = !app.export_options.include_thinking,
    ))
    .child(
        row()
            .gap(SPACE_2)
            .justify(Justify::End)
            .child(
                controls::ghost(k, "export-cancel".to_owned(), "Cancel", "Cancel", false)
                    .on_press(|app: &mut App| app.close_popover()),
            )
            .child(
                forms::action(
                    k,
                    "export-confirm",
                    "Export",
                    forms::Kind::Primary,
                    true,
                    true,
                )
                .on_press(|app: &mut App| app.export_chat_with_options()),
            ),
    )
}

/// A line of the list's foot. What it is for is a `hint` of two or three quiet words at its end:
/// a tooltip would lie over the rows next to it.
pub(crate) fn foot_row(k: &Tokens, key: &str, says: &str, hint: &str, disabled: bool) -> V {
    let mut b = controls::button(k, key.to_owned(), says, disabled)
        .w_full()
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .gap(SPACE_2)
        .justify(Justify::SpaceBetween)
        .child(words(says, SIZE_UI, LEADING, k.fg));
    if !hint.is_empty() {
        b = b.child(words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    }
    if disabled {
        b
    } else {
        b.hover_fill(k.bg_hover)
    }
}

/// Puts the open list away, then does `work`.
fn closing(app: &mut App, work: impl FnOnce(&mut App)) {
    app.close_popover();
    work(app);
}

/// `Show archived`, a checkbox at the line's end.
fn archived_switch(app: &App, k: &Tokens) -> V {
    let on = app.archived;
    let mark = crate::sheet::checkbox(k, on);
    controls::button(k, "show-archived".to_owned(), "Show archived", false)
        .role(Role::Checkbox)
        .checked(on)
        .w_full()
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .justify(Justify::SpaceBetween)
        .hover_fill(k.bg_hover)
        .on_press(|app: &mut App| app.archived = !app.archived)
        .child(words("Show archived", SIZE_UI, LEADING, k.fg))
        .child(mark)
}

/// `li`: a conversation, with its actions behind `…`, or the form that names it.
fn talk(app: &App, k: &Tokens, c: &Conversation, shown: &str) -> V {
    let id = c.id.clone();
    if let Some((renaming, name)) = &app.renaming
        && renaming == &c.id
    {
        let save = id.clone();
        return row()
            .key(format!("talk-{}", c.id))
            .gap(SPACE_1)
            .align(Align::Center)
            .pad_xy(SPACE_2, SPACE_1)
            .child(
                text_field(RENAME)
                    .label("Name of the conversation")
                    .value(name)
                    .placeholder(if c.title.is_empty() {
                        "A name"
                    } else {
                        &c.title
                    })
                    .max_len(80)
                    .on_change(|app: &mut App, _, new| {
                        if let Some((_, name)) = &mut app.renaming {
                            *name = new.to_owned();
                        }
                    })
                    .on_submit({
                        let id = save.clone();
                        move |app: &mut App, _| app.save_name(&id)
                    })
                    .w(0.0)
                    .grow(1.0)
                    .h(FIELD_H)
                    .pad_xy(SPACE_3, 0.0)
                    .radius(RADIUS_M)
                    .fill(k.bg_field)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg)
                    .focus_ring(k.accent),
            )
            .child(
                controls::action(
                    k,
                    format!("rename-cancel-{}", c.id),
                    "Cancel",
                    controls::Kind::Ghost,
                    false,
                    true,
                )
                .on_press(|app: &mut App| app.renaming = None),
            )
            .child(
                controls::action(
                    k,
                    format!("rename-save-{}", c.id),
                    "Save",
                    controls::Kind::Primary,
                    false,
                    true,
                )
                .on_press(move |app: &mut App| app.save_name(&save)),
            );
    }
    let label = conversations::label(c);
    let acting = app.acting.as_deref() == Some(c.id.as_str());
    let draft = crate::unsent::words_of(app, k, c);
    let says = if draft.is_some() {
        format!("{label}, draft")
    } else {
        label.to_owned()
    };
    let said = draft.unwrap_or_else(|| {
        let when = if c.busy {
            "Working…".to_owned()
        } else {
            conversations::when(c.touched_at, app.now, &app.zone)
        };
        words(when, SIZE_SMALL, LEADING_SMALL, k.fg_muted).shrink(0.0)
    });
    let mut name: Vec<V> = Vec::new();
    if c.pinned {
        name.push(
            sign(Glyph::Pin, SIZE_SMALL, k.fg_muted)
                .shrink(0.0)
                .label("Pinned"),
        );
    }
    name.push(
        text(label)
            .min_w(0.0)
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
    );
    if c.ephemeral {
        name.push(
            row()
                .shrink(0.0)
                .pad_xy(SPACE_1, 0.0)
                .radius(RADIUS_S)
                .fill(k.bg_soft_2)
                .child(
                    text("Temporary")
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .color(k.fg_muted),
                ),
        );
    }
    let pick = id.clone();
    let mut main = controls::button(k, format!("talk-pick-{}", c.id), &says, false)
        .w(0.0)
        .grow(1.0)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .gap(SPACE_2)
        .on_press(move |app: &mut App| {
            app.close_popover();
            app.show_conversation(&pick);
        })
        .child(
            row()
                .gap(SPACE_1)
                .align(Align::Center)
                .w(0.0)
                .grow(1.0)
                .children(name),
        )
        .child(said);
    if c.id == shown {
        main = main.child(
            sign(Glyph::Check, ICON, k.fg_muted)
                .shrink(0.0)
                .label("Open now"),
        );
    }
    let more = id.clone();
    // One line, lit whole: its `…` is in it, as far from its end as from its top.
    let line = row()
        .align(Align::Center)
        .radius(RADIUS_M)
        .pad_edges(weft::Edges {
            top: 0.0,
            right: (CONTROL_H - CONTROL_H_SMALL) / 2.0,
            bottom: 0.0,
            left: 0.0,
        })
        .hover_fill(k.bg_hover)
        // Without it the fill does not slide from line to line.
        .animate(weft::motion::Motion::ease(FAST))
        .child(main)
        .child(
            controls::icon(
                k,
                format!("talk-more-{}", c.id),
                &format!("Actions for {label}"),
                Glyph::Ellipsis,
                true,
                false,
            )
            .tip("Actions")
            .expanded(acting)
            .on_press(move |app: &mut App| {
                app.acting = if app.acting.as_deref() == Some(more.as_str()) {
                    None
                } else {
                    Some(more.clone())
                };
            }),
        );
    let mut li = col()
        .key(format!("talk-{}", c.id))
        .role(Role::ListItem)
        .shrink(0.0)
        .child(line);
    if acting {
        let (pin, name, archive, promote) = (id.clone(), id.clone(), id.clone(), id);
        let (pinned, archived, ephemeral) = (c.pinned, c.archived, c.ephemeral);
        let current = c.name.clone();
        let asked = c.clone();
        // No gap: a button's own padding parts the words, and five of them just fit the list.
        let mut action_row = row().w_full().justify(Justify::End).pad_edges(weft::Edges {
            top: 0.0,
            right: SPACE_2,
            bottom: SPACE_1,
            left: SPACE_2,
        });
        if ephemeral {
            action_row = action_row.child(
                controls::ghost(k, format!("talk-promote-{}", c.id), "Keep", "Keep", false)
                    .on_press(move |app: &mut App| {
                        app.acting = None;
                        app.promote_conversation(&promote);
                    }),
            );
        }
        li = li.child(
            action_row
                .child(
                    controls::ghost(
                        k,
                        format!("talk-pin-{}", c.id),
                        if pinned { "Unpin" } else { "Pin" },
                        if pinned { "Unpin" } else { "Pin" },
                        false,
                    )
                    .on_press(move |app: &mut App| {
                        app.acting = None;
                        app.change_conversation(&pin, Change::Pinned(!pinned));
                    }),
                )
                .child(
                    controls::ghost(
                        k,
                        format!("talk-rename-{}", c.id),
                        "Rename",
                        "Rename",
                        false,
                    )
                    .on_press_with(move |app: &mut App, act| {
                        app.renaming = Some((name.clone(), current.clone()));
                        app.acting = None;
                        act.focus(RENAME);
                    }),
                )
                .child(
                    controls::ghost(
                        k,
                        format!("talk-archive-{}", c.id),
                        if archived { "Restore" } else { "Archive" },
                        if archived { "Restore" } else { "Archive" },
                        false,
                    )
                    .on_press(move |app: &mut App| {
                        app.acting = None;
                        app.change_conversation(&archive, Change::Archived(!archived));
                    }),
                )
                .child(
                    controls::ghost(
                        k,
                        format!("talk-delete-{}", c.id),
                        "Delete…",
                        "Delete…",
                        false,
                    )
                    .on_press(move |app: &mut App| crate::conversation_delete::ask(app, &asked)),
                ),
        );
    }
    li
}

// ---- What is attached to the next message ----

/// `.attached`: the message that is being edited, and the files that go with the next one.
pub fn attached(app: &App, k: &Tokens) -> Option<V> {
    if app.editing.is_none() && app.state.files.is_empty() {
        return None;
    }
    let mut list = wrap_row()
        .key("attached")
        .role(Role::Group)
        .label("Attached to the message")
        .shrink(0.0)
        .gap(SPACE_1)
        .line_gap(SPACE_1);
    if app.editing.is_some() {
        let keep = app.rewind_keep_lesson;
        list = list.child(
            pill(k, "editing".to_owned())
                .child(words(
                    "Editing a message: sending replaces it and what followed.",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg,
                ))
                .child(
                    controls::button(k, "editing-keep-lesson".to_owned(), "Keep lesson", false)
                        .role(Role::Checkbox)
                        .checked(keep)
                        .h(CONTROL_H_SMALL)
                        .pad_xy(SPACE_2, 0.0)
                        .gap(SPACE_1)
                        .hover_fill(k.fill_hover())
                        .tip("Keep a short summary lesson from the discarded branch")
                        .on_press(|app: &mut App| {
                            app.rewind_keep_lesson = !app.rewind_keep_lesson;
                        })
                        .child(crate::sheet::checkbox(k, keep))
                        .child(words("Keep lesson", SIZE_SMALL, LEADING_SMALL, k.fg)),
                )
                .child(
                    controls::ghost(
                        k,
                        "editing-cancel".to_owned(),
                        "Cancel editing",
                        "Cancel",
                        false,
                    )
                    .on_press(|app: &mut App| app.cancel_edit()),
                ),
        );
    }
    Some(list.children(files(app, k)))
}

/// A pill of what goes with the message.
fn pill(k: &Tokens, key: String) -> V {
    row()
        .key(key)
        .gap(SPACE_1)
        .align(Align::Center)
        .min_w(0.0)
        .max_w(THREAD_W)
        .pad_edges(weft::Edges {
            top: SPACE_0,
            right: SPACE_0,
            bottom: SPACE_0,
            left: SPACE_3,
        })
        // The corner of the message box, less its inset.
        .radius(RADIUS_BOX - SPACE_2)
        .fill(k.tile_fill())
}

/// A long name makes room for why its file cannot go, up to this width.
const WHY_W: f32 = 320.0;

/// The files that go with the next message, in a chat and in Quick Ask: a pill for each, with why
/// it cannot go, and a button that takes it out.
pub(crate) fn files(app: &App, k: &Tokens) -> Vec<V> {
    let file = |f: &crate::state::Attachment| {
        let id = f.id;
        let name = attach::shown(&f.name);
        let mut p = pill(k, format!("file-{id}"))
            .child(sign(Glyph::Paperclip, SIZE_SMALL, k.fg_muted).shrink(0.0))
            .child(
                text(&name)
                    .min_w(0.0)
                    .max_lines(1)
                    .tooltip_when_cut()
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg),
            );
        if let Some(why) = &f.error {
            p = p.child(
                text(why)
                    .max_w(WHY_W)
                    .shrink(0.0)
                    .max_lines(1)
                    .tooltip_when_cut()
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.danger),
            );
        } else if f.path.is_none() && !f.held {
            p = p.child(words("…", SIZE_SMALL, LEADING_SMALL, k.fg_muted));
        }
        p.child(
            controls::ghost(
                k,
                format!("file-remove-{id}"),
                &format!("Remove {name}"),
                "",
                false,
            )
            .pad_xy(SPACE_2, 0.0)
            .shrink(0.0)
            .on_press(move |app: &mut App| {
                app.state.remove_file(id);
                crate::meeting::follow(app);
            })
            .child(sign(Glyph::X, SIZE_SMALL, k.fg)),
        )
    };
    app.state.files.iter().map(file).collect()
}

/// `.note`, with a path in it: where an export went.
pub fn saved(path: &str, k: &Tokens) -> V {
    let spans: Vec<Span> = vec![span("Saved to "), span(path.to_owned()).mono()];
    rich(spans)
        .role(Role::Status)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg_muted)
}
