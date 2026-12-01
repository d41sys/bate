//! What the bot may do: its permissions by kind, what is always allowed, what is allowed in one
//! conversation, the connector tools that are blocked, and its secrets (`get_permissions`,
//! `set_permission`, `delete_grant`, `block_tool`, `list_secrets`, `remove_secret`).

use crate::app::App;
use crate::bot_settings_rows::{Ctx, Hint, code_span, problem, row_of, run};
use crate::controls;
use crate::forms;
use crate::reveal::{self, Piece};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use weft::{El, Span, span};

type V = El<App>;

/// The kinds of what a bot may do, in the order of the page.
pub const KINDS: [&str; 7] = [
    "read",
    "write",
    "run",
    "connector",
    "desktop",
    "apple_read",
    "apple_change",
];

/// The words of a kind.
pub fn action(kind: &str) -> &'static str {
    match kind {
        "read" => "Read files",
        "write" => "Change files",
        "run" => "Run commands",
        "connector" => "Use connectors",
        "desktop" => "See and control other apps",
        "apple_read" => "Read Messages, Mail, Notes, Reminders, Calendar, Contacts",
        "apple_change" => "Send and change in those apps (always shows what it sends)",
        _ => "Use something this window does not know",
    }
}

/// What `get_permissions` says.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Permissions {
    pub levels: HashMap<String, String>,
    pub grants: Vec<Grant>,
    pub conversation_grants: Vec<ConversationGrant>,
    /// The connector tools blocked for the bot, `<connector>__<tool>`.
    pub blocked: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Grant {
    pub kind: String,
    pub target: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConversationGrant {
    pub kind: String,
    pub target: String,
    pub conversation: String,
    pub title: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Secrets {
    pub secrets: Vec<Secret>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Secret {
    pub name: String,
    pub site: String,
}

/// `Revealed` in a `code`: a text, with each character nobody can see drawn as its code point.
fn revealed(k: &Tokens, text: &str) -> Vec<Span> {
    reveal::reveal(text)
        .into_iter()
        .map(|piece| match piece {
            Piece::Plain(text) => code_span(k, &text),
            Piece::Hidden { code, .. } => span(format!("\u{2009}{code}\u{2009}"))
                .mono()
                .size(SIZE_SMALL)
                .weight(WEIGHT_STRONG)
                .color(k.warn)
                .background(k.warn_soft),
        })
        .collect()
}

/// A row's `Remove`-like button: small, with the words a reader of the screen gets.
fn remove(cx: Ctx<'_>, key: String, label: &str, words: &str) -> V {
    controls::small(cx.k, key, label, words, false)
}

fn permissions(cx: Ctx<'_>) -> Option<Permissions> {
    cx.app.state.pages.value(&cx.key("permissions"))
}

/// `What the bot may do`: one row for each kind, its level a choice.
pub fn may(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let mut rows: Vec<V> = Vec::new();
    let found = permissions(cx);
    let load = cx.app.state.pages.error(&cx.key("permissions"));
    if found.is_none() && load.is_none() {
        rows.push(forms::note(k, "Loading…"));
    }
    if let Some(message) = load {
        rows.push(forms::error(k, message).pad_xy(0.0, SPACE_2));
    }
    if let Some(found) = &found {
        for kind in KINDS {
            let level = found.levels.get(kind).map_or("", String::as_str);
            let agent = cx.bot.agent.is_some();
            let mut options: Vec<(&str, &str)> = Vec::new();
            if kind != "apple_change" {
                options.push(("always", "always"));
            }
            if kind == "connector" && (!agent || level == "read_only") {
                options.push(("read_only", "read-only tools without asking"));
            }
            options.push(("ask", "ask me"));
            options.push(("never", "never"));
            let hint = if kind != "connector" {
                None
            } else if agent {
                Some(
                    "An installed agent runs connector tools itself, so read-only tools without asking is not offered.",
                )
            } else if level == "read_only" {
                Some(
                    "A tool its connector marks read-only runs without a question once you have confirmed it under Add-ons. Every other tool asks.",
                )
            } else {
                None
            };
            let name = format!("perm-{kind}");
            let (id, kind_of) = (cx.bot.id.clone(), kind.to_owned());
            let choice = cx.select(&name, action(kind), &options, level, {
                let name = name.clone();
                move |app, level| {
                    run(
                        app,
                        &id,
                        &name,
                        "set_permission",
                        json!({"bot": id, "kind": kind_of, "level": level}),
                    )
                }
            });
            rows.push(
                row_of(cx, action(kind))
                    .hint(hint)
                    .saved(&name)
                    .failing(&name)
                    .control(choice),
            );
        }
    }
    forms::group(k, "may", "What the bot may do", rows)
}

/// `Always allowed`.
pub fn always(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let found = permissions(cx)?;
    let mut rows: Vec<V> = Vec::new();
    if found.grants.is_empty() {
        rows.push(forms::note(
            k,
            "Nothing yet. Choose Always on a question and it shows here.",
        ));
    }
    for (n, grant) in found.grants.iter().enumerate() {
        let (id, kind, target) = (cx.bot.id.clone(), grant.kind.clone(), grant.target.clone());
        let label = format!("Remove: {}, {}", action(&grant.kind), grant.target);
        rows.push(
            row_of(cx, action(&grant.kind))
                .hint(Hint::Rich(revealed(k, &grant.target)))
                .control(
                    remove(cx, cx.key(&format!("grant-{n}")), &label, "Remove").on_press(
                        move |app: &mut App| {
                            run(
                                app,
                                &id,
                                "grants",
                                "delete_grant",
                                json!({"bot": id, "kind": kind, "target": target}),
                            )
                        },
                    ),
                ),
        );
    }
    rows.extend(problem(cx, "grants"));
    Some(forms::group(k, "always", "Always allowed", rows))
}

/// `Allowed in one conversation`, when there is any.
pub fn in_conversation(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let found = permissions(cx)?;
    if found.conversation_grants.is_empty() {
        return None;
    }
    let mut rows: Vec<V> = Vec::new();
    for (n, grant) in found.conversation_grants.iter().enumerate() {
        let mut hint = revealed(k, &grant.target);
        hint.push(span(if grant.title.is_empty() {
            " in a conversation with no title yet. It ends with that conversation.".to_owned()
        } else {
            format!(" in “{}”. It ends with that conversation.", grant.title)
        }));
        let (id, kind, target, conversation) = (
            cx.bot.id.clone(),
            grant.kind.clone(),
            grant.target.clone(),
            grant.conversation.clone(),
        );
        let label = format!(
            "Remove: {}, {}, in one conversation",
            action(&grant.kind),
            grant.target
        );
        rows.push(
            row_of(cx, action(&grant.kind))
                .hint(Hint::Rich(hint))
                .control(
                    remove(cx, cx.key(&format!("conversation-grant-{n}")), &label, "Remove")
                        .on_press(move |app: &mut App| {
                            run(
                                app,
                                &id,
                                "grants",
                                "delete_grant",
                                json!({"bot": id, "kind": kind, "target": target, "conversation": conversation}),
                            )
                        }),
                ),
        );
    }
    Some(forms::group(
        k,
        "in-conversation",
        "Allowed in one conversation",
        rows,
    ))
}

/// `Blocked tools`, when there is any.
pub fn blocked(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let found = permissions(cx)?;
    if found.blocked.is_empty() {
        return None;
    }
    let mut rows: Vec<V> = Vec::new();
    if cx.bot.agent.is_some() {
        rows.push(forms::note(
            k,
            "This bot runs on an installed agent, which uses its connectors itself: blocking does not reach it.",
        ));
    }
    for (n, tool) in found.blocked.iter().enumerate() {
        let (id, name) = (cx.bot.id.clone(), tool.clone());
        let hint = vec![
            code_span(k, tool),
            span(": not offered to the bot, and refused if called."),
        ];
        rows.push(
            row_of(cx, "Use connectors").hint(Hint::Rich(hint)).control(
                remove(
                    cx,
                    cx.key(&format!("unblock-{n}")),
                    &format!("Unblock {tool}"),
                    "Unblock",
                )
                .on_press(move |app: &mut App| {
                    run(
                        app,
                        &id,
                        "blocked",
                        "block_tool",
                        json!({"bot": id, "tool": name, "blocked": false}),
                    )
                }),
            ),
        );
    }
    rows.extend(problem(cx, "blocked"));
    Some(forms::group(k, "blocked", "Blocked tools", rows))
}

/// `Secrets`: the names of what the bot types into a page, and Remove for each.
pub fn secrets(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let listed: Secrets = cx
        .app
        .state
        .pages
        .value(&cx.key("secrets"))
        .unwrap_or_default();
    let mut rows: Vec<V> = Vec::new();
    if listed.secrets.is_empty() {
        rows.push(forms::note(
            k,
            "Nothing yet. A bot asks for one in a card when a page needs a sign-in.",
        ));
    }
    for (n, secret) in listed.secrets.iter().enumerate() {
        let (id, name) = (cx.bot.id.clone(), secret.name.clone());
        let hint = vec![
            span("For "),
            code_span(k, &secret.site),
            span(". The bot types it there and never sees it."),
        ];
        let label = format!("Remove the secret {} for {}", secret.name, secret.site);
        rows.push(row_of(cx, &secret.name).hint(Hint::Rich(hint)).control(
            remove(cx, cx.key(&format!("secret-{n}")), &label, "Remove").on_press(
                move |app: &mut App| {
                    run(
                        app,
                        &id,
                        "secrets",
                        "remove_secret",
                        json!({"bot": id, "name": name}),
                    )
                },
            ),
        ));
    }
    let why = cx.failure("secrets").or_else(|| {
        cx.app
            .state
            .pages
            .error(&cx.key("secrets"))
            .map(str::to_owned)
    });
    if let Some(why) = why {
        rows.push(forms::error(k, &why).pad_xy(0.0, SPACE_2));
    }
    forms::group(k, "secrets", "Secrets", rows)
}
