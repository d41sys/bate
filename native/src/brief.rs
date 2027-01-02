//! A Brief action as the person decides it: the one drawing of it, in the conversation, in Briefs
//! History and on Today, and what its buttons send. The service owns its status, revision,
//! preview and risk; here is only what the person has typed into an edit of it.

use crate::app::{App, COMPOSER};
use crate::controls;
use crate::forms::{self, Kind};
use crate::resource::Failure;
use crate::times;
use crate::tokens::*;
use crate::view::avatar;
use proto::brief::{ActionStatus, BriefAction, BriefCard, Risk};
use serde_json::{Map, Value, json};
use weft::{Align, Cx, El, Role, col, row, text, wrap_row};

type V = El<App>;

/// The actions whose editor is open, by the key of each, with the names of its fields.
#[derive(Debug, Default)]
pub struct Editors(Vec<String>);

/// What became of a Brief action, in the person's words.
pub(crate) fn status_words(status: ActionStatus) -> &'static str {
    match status {
        ActionStatus::Pending => "Waiting for you",
        ActionStatus::Executing => "Running…",
        ActionStatus::Completed => "Done",
        ActionStatus::Failed => "Failed",
        ActionStatus::Uncertain => "Outcome unknown: it may have happened",
        ActionStatus::Dismissed => "Dismissed",
        ActionStatus::Quarantined => "Cannot be run",
    }
}

/// The action, named: what is typed, sent and told of it goes by this, whatever screen shows it.
#[derive(Clone)]
struct Of {
    bot: String,
    card: String,
    action: String,
}

impl Of {
    fn key(&self) -> String {
        format!("brief:{}:{}:{}", self.bot, self.card, self.action)
    }

    fn edit_key(&self) -> String {
        format!("{}:edit", self.key())
    }

    fn field_key(&self, name: &str) -> String {
        format!("{}:field:{name}", self.key())
    }
}

/// Whether a decision on the action is on its way: another press does nothing.
fn busy(app: &App, of: &Of) -> bool {
    let saves = &app.state.pages.saves;
    saves.busy(&of.key()) || saves.busy(&of.edit_key())
}

/// Sends the person's decision on the revision of the action they were shown.
fn decide(app: &mut App, of: &Of, key: &str, decision: &str, revision: u32, arguments: Value) {
    if busy(app, of) {
        return;
    }
    let mut fields = json!({"bot": of.bot, "brief": of.card, "action": of.action,
        "decision": decision, "revision": revision});
    if !arguments.is_null() {
        fields["arguments"] = arguments;
    }
    app.run(key, "act_brief", fields, &[]);
}

/// A string is typed as it is; any other value as JSON.
fn shown(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The fields the person typed into, each with the type the action's argument has.
fn typed(app: &App, of: &Of, act: &BriefAction) -> Result<Map<String, Value>, String> {
    let mut arguments = Map::new();
    for name in &act.editable_fields {
        let Some(words) = app.forms.typed(&of.field_key(name)) else {
            continue;
        };
        let value = match act.arguments.get(name) {
            None | Some(Value::String(_)) => Value::String(words.to_owned()),
            Some(old) => serde_json::from_str::<Value>(words)
                .ok()
                .filter(|v| std::mem::discriminant(v) == std::mem::discriminant(old))
                .ok_or_else(|| {
                    format!("`{name}` must stay the kind of value it was, such as {old}")
                })?,
        };
        arguments.insert(name.clone(), value);
    }
    Ok(arguments)
}

fn save(app: &mut App, of: &Of, act: &BriefAction) {
    match typed(app, of, act) {
        Ok(arguments) => decide(
            app,
            of,
            &of.edit_key(),
            "edit",
            act.revision,
            Value::Object(arguments),
        ),
        Err(message) => app.state.pages.saves.failed(
            &of.edit_key(),
            Failure {
                message,
                code: "bad_request".to_owned(),
            },
        ),
    }
}

/// The editor is closed and what was typed in it is dropped.
fn close(app: &mut App, key: &str) {
    app.brief_editors.0.retain(|k| k != key);
    app.forms.forget_prefix(&format!("{key}:field:"));
    let edit = format!("{key}:edit");
    app.state.pages.saves.clear(&edit);
    app.state.pages.saves.forget_output(&edit);
}

/// An edit the service took closes its editor. Run after every line taken in.
pub fn after_lines(app: &mut App) {
    let saved: Vec<String> = (app.brief_editors.0.iter())
        .filter(|key| (app.state.pages.saves.output(&format!("{key}:edit"))).is_some())
        .cloned()
        .collect();
    for key in saved {
        close(app, &key);
    }
}

/// A card of any bot, with its bot, when it was proposed, the way to its conversation and every
/// action; `place` starts the keys of its elements. `offered` is one more thing to do with the card
/// as a whole, and stands in its first line. `main`: the first action that waits has the page's
/// main button.
pub fn card(
    cx: &Cx,
    app: &App,
    k: &Tokens,
    place: &str,
    card: &BriefCard,
    offered: Option<V>,
    main: bool,
) -> V {
    let bot = app.state.bots.iter().find(|b| b.id == card.bot);
    let bot_name = bot.map_or(card.bot.as_str(), |b| b.name.as_str());
    let when = times::day_time(&app.zone, card.at_ms as i64, app.now);
    let mut header = row().gap(SPACE_2).align(Align::Center);
    if let Some(bot) = bot {
        header = header.child(avatar(bot, AVATAR, k));
    }
    header = header
        .child(
            text(bot_name)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        )
        .child(small(k, &when).w(0.0).grow(1.0))
        .children(offered);
    if !card.conversation.is_empty() {
        let (open_bot, open_conv) = (card.bot.clone(), card.conversation.clone());
        header = header.child(
            forms::action(
                k,
                format!("{place}-open-{}-{}", card.bot, card.id),
                "Open",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&open_bot, &open_conv);
                act.focus(COMPOSER);
            }),
        );
    }
    let mut out = col()
        .key(format!("{place}-{}-{}", card.bot, card.id))
        .shrink(0.0)
        .pad(SPACE_4)
        .gap(PART_GAP)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .child(header)
        .child(forms::named(
            text(&card.title)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
            vec![small(k, &card.summary)],
        ));
    let first = (card.actions.iter()).position(|a| a.status == ActionStatus::Pending);
    for (at, act) in card.actions.iter().enumerate() {
        let main = main && first == Some(at);
        let on = On {
            place,
            bot: &card.bot,
            card: &card.id,
        };
        out = out.child(action(cx, app, k, on, act, main));
    }
    out
}

/// The card an action is on, and the `place` that shows it, which starts its elements' keys.
pub struct On<'a> {
    pub place: &'a str,
    pub bot: &'a str,
    pub card: &'a str,
}

/// The row of one action of a card; `main` makes its Approve the main button.
pub fn action(
    cx: &Cx,
    app: &App,
    k: &Tokens,
    On { place, bot, card }: On<'_>,
    act: &BriefAction,
    main: bool,
) -> V {
    let of = Of {
        bot: bot.to_owned(),
        card: card.to_owned(),
        action: act.id.clone(),
    };
    let element = format!("{place}-{card}-{}", act.id);
    let (tone, risk) = match act.risk {
        Risk::Low => (weft_kit::Tone::Neutral, "Low risk"),
        Risk::Medium => (weft_kit::Tone::Warning, "Medium risk"),
        Risk::High => (weft_kit::Tone::Danger, "High risk"),
    };
    // A row of the card, over a line: what it is, how it stands, and (while there is still
    // something to decide) what is at stake.
    let open = matches!(
        act.status,
        ActionStatus::Pending | ActionStatus::Executing | ActionStatus::Uncertain
    );
    let state = match act.status {
        ActionStatus::Pending => weft_kit::Tone::Warning,
        ActionStatus::Executing => weft_kit::Tone::Accent,
        ActionStatus::Completed => weft_kit::Tone::Success,
        ActionStatus::Failed | ActionStatus::Uncertain | ActionStatus::Quarantined => {
            weft_kit::Tone::Danger
        }
        ActionStatus::Dismissed => weft_kit::Tone::Neutral,
    };
    let pill = |words: &str, tone| controls::tag(k, words, tone);
    let mut head = wrap_row().gap(SPACE_2).align(Align::Center).child(
        text(&act.label)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .weight(if open { WEIGHT_STRONG } else { 400 })
            .color(if open { k.fg } else { k.fg_muted })
            .min_w(0.0)
            .grow(1.0),
    );
    head = head.child(pill(status_words(act.status), state));
    if open {
        head = head.child(pill(risk, tone));
    }
    let mut out = col()
        .key(element.clone())
        .role(Role::Group)
        .label(&act.label)
        .shrink(0.0)
        .gap(PART_GAP)
        .pad_edges(weft::Edges {
            top: SPACE_2,
            ..weft::Edges::default()
        });
    // Whole, however long: the page it is on scrolls, and nothing of it is cut off.
    let preview = (!act.preview.trim().is_empty()).then(|| {
        text(&act.preview)
            .key(format!("{element}-preview"))
            .font_size(SIZE_SMALL)
            .line_height(LEADING_SMALL)
            .color(k.fg)
            .selectable()
            .shrink(0.0)
    });
    out = out.child(forms::named(head, preview.into_iter().collect()));
    let pending = act.status == ActionStatus::Pending;
    let idle = !busy(app, &of);
    let button = |name: &str, words: &str, kind: Kind| {
        forms::action(k, format!("{element}-{name}"), words, kind, true, idle)
    };
    let editing = app.brief_editors.0.contains(&of.key());
    if editing {
        for name in &act.editable_fields {
            let key = of.field_key(name);
            let saved = shown(act.arguments.get(name));
            let id = format!("{element}-field-{name}");
            out = out.child(
                col()
                    .gap(NAME_GAP)
                    .child(small(k, name))
                    .child(forms::area_under(app, k, &id, &key, name, &saved, 3).build(cx)),
            );
        }
        let (at, key) = (of.clone(), of.key());
        let buttons = if pending {
            let act = act.clone();
            vec![
                button("save", "Save", Kind::Primary)
                    .on_press(move |app: &mut App| save(app, &at, &act)),
                button("cancel", "Cancel", Kind::Fill)
                    .on_press(move |app: &mut App| close(app, &key)),
            ]
        } else {
            out = out.child(small(
                k,
                "Your edit was not saved: this action no longer waits.",
            ));
            vec![
                button("cancel", "Discard", Kind::Fill)
                    .on_press(move |app: &mut App| close(app, &key)),
            ]
        };
        out = out.child(forms::actions(buttons));
    } else if pending {
        let revision = act.revision;
        let press = |decision: &'static str| {
            let at = of.clone();
            move |app: &mut App| decide(app, &at, &at.key(), decision, revision, Value::Null)
        };
        let approve = if main { Kind::Primary } else { Kind::Fill };
        let mut buttons = vec![button("approve", "Approve", approve).on_press(press("approve"))];
        if !act.editable_fields.is_empty() {
            let key = of.key();
            buttons.push(
                button("edit", "Edit", Kind::Fill).on_press(move |app: &mut App| {
                    app.state.pages.saves.clear(&key);
                    app.state.pages.saves.forget_output(&format!("{key}:edit"));
                    app.brief_editors.0.push(key.clone());
                }),
            );
        }
        buttons.push(button("dismiss", "Dismiss", Kind::Fill).on_press(press("dismiss")));
        out = out.child(forms::actions(buttons));
    }
    let saves = &app.state.pages.saves;
    let failed = saves.error(&of.edit_key()).or(saves.error(&of.key()));
    let went_wrong = matches!(act.status, ActionStatus::Failed | ActionStatus::Uncertain);
    if let Some(why) = failed.filter(|_| pending || editing || went_wrong) {
        out = out.child(forms::error(k, why));
    }
    out
}

fn small(k: &Tokens, words: &str) -> V {
    text(words)
        .font_size(SIZE_SMALL)
        .line_height(LEADING_SMALL)
        .color(k.fg_muted)
        .shrink(0.0)
}
