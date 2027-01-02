//! What the bot may do: its permissions by kind, what is always allowed, what is allowed in one
//! conversation, the connector tools that are blocked, and its secrets (`get_permissions`,
//! `set_permission`, `delete_grant`, `block_tool`, `list_secrets`, `remove_secret`).

use crate::app::App;
use crate::ask::named;
use crate::bot_settings_rows::{Ctx, Hint, code_span, key, problem, row_of, run};
use crate::controls::{self, words};
use crate::conversations;
use crate::forms::{self, Kind};
use crate::reveal::{self, Piece};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use weft::{El, Span, col, span};

type V = El<App>;

/// The kinds of what a bot may do, in the order of the page.
pub const KINDS: [&str; 8] = [
    "read",
    "write",
    "run",
    "connector",
    "desktop",
    // Only for a bot on an installed agent, which is asked by site.
    "browser_read",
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
        "browser_read" => "Open web pages",
        "browser_act" => "Click and type on web pages",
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

/// What `list_approvals` says.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Approvals {
    pub entries: Vec<Approval>,
    pub chain_ok: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Approval {
    pub at: i64,
    pub kind: String,
    pub target: String,
    pub decision: String,
    pub scope: String,
    pub answered_by: String,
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
            if kind == "browser_read" && !agent {
                continue;
            }
            let mut options: Vec<(&str, &str)> = Vec::new();
            if kind != "apple_change" {
                options.push(("always", "Always"));
            }
            if kind == "connector" && (!agent || level == "read_only") {
                options.push(("read_only", "Read-only tools without asking"));
            }
            options.push(("ask", "Ask me"));
            options.push(("never", "Never"));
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
        let label = format!("Remove: {}, {}", action(&grant.kind), named(&grant.target));
        rows.push(
            row_of(cx, action(&grant.kind))
                .hint(Hint::Rich(revealed(k, &named(&grant.target))))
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
        let mut hint = revealed(k, &named(&grant.target));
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
            named(&grant.target)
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

/// Validates inputs and builds the `put_secret` request payload.
pub fn put_secret_payload(
    bot_id: &str,
    name: &str,
    site: &str,
    value: &str,
) -> Result<Value, String> {
    let name = name.trim();
    if !proto::secrets::name_ok(name) {
        return Err("Secret name must be 1 to 64 letters, digits, `-`, `_`, or `.`.".to_owned());
    }
    let Some(host) = proto::secrets::host(site) else {
        return Err("Site must be a host name such as example.com, or its web address.".to_owned());
    };
    if value.is_empty()
        || value.chars().count() > proto::secrets::MAX_VALUE
        || value.contains(char::is_control)
    {
        return Err(format!(
            "Secret value must be one line of 1 to {} characters.",
            proto::secrets::MAX_VALUE
        ));
    }
    Ok(json!({
        "bot": bot_id,
        "name": name,
        "site": host,
        "value": value,
    }))
}

fn open_secret_form(app: &mut App, bot_id: &str) {
    app.state.pages.saves.clear(&key(bot_id, "secret-put"));
    app.state.pages.saves.edit(&key(bot_id, "secret-put"));
    app.forms.set(&key(bot_id, "secret-name"), "");
    app.forms.set(&key(bot_id, "secret-site"), "");
    forms::wipe_string(&mut app.bot_settings.secret_value);
    app.bot_settings.secret_error = None;
    app.forms.set_open(&key(bot_id, "secret-add-open"), true);
}

/// The fields of the form, by key. Of the value it is only known whether it was written in.
pub fn secret_fields(bot_id: &str) -> [String; 3] {
    ["secret-name", "secret-site", "secret-value"].map(|name| key(bot_id, name))
}

pub fn close_secret_form(app: &mut App, bot_id: &str) {
    forms::wipe_string(&mut app.bot_settings.secret_value);
    app.bot_settings.secret_error = None;
    for field in secret_fields(bot_id) {
        app.forms.forget(&field);
    }
    app.forms.set_open(&key(bot_id, "secret-add-open"), false);
}

fn submit_secret_form(app: &mut App, bot_id: &str) {
    let name = app.forms.value(&key(bot_id, "secret-name"), "").to_owned();
    let site = app.forms.value(&key(bot_id, "secret-site"), "").to_owned();
    let payload = put_secret_payload(bot_id, &name, &site, &app.bot_settings.secret_value);
    match payload {
        Ok(fields) => {
            // The typed secret stays until the save succeeds, so a refusal can be retried.
            app.bot_settings.secret_error = None;
            let secrets_k = key(bot_id, "secrets");
            let put_k = key(bot_id, "secret-put");
            app.state.pages.saves.edit(&put_k);
            app.forms
                .send(&secret_fields(bot_id).each_ref().map(String::as_str));
            app.run(&put_k, "put_secret", fields, &[&secrets_k]);
        }
        Err(why) => {
            app.bot_settings.secret_error = Some(why);
        }
    }
}

/// What was decided, how far it reaches and who said so: "Allowed once, in this window".
fn decided(a: &Approval) -> String {
    let decision = match a.decision.as_str() {
        "allowed" => "Allowed",
        "denied" => "Denied",
        "revoked" => "Removed",
        "expired" => "Expired",
        _ => "Decided",
    };
    let scope = match a.scope.as_str() {
        "once" => " once",
        "conversation" => " in one conversation",
        "always" => " always",
        _ => "",
    };
    let by = match a.answered_by.as_str() {
        "window" => ", in this window",
        "device" => ", from a paired device",
        "channel" => ", from a chat",
        "rule" => ", by a standing permission",
        _ => "",
    };
    format!("{decision}{scope}{by}")
}

/// `Approval history`: what the bot was allowed or refused, newest first.
pub fn history(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let found: Approvals = cx.app.state.pages.value(&cx.key("approvals"))?;
    let mut rows: Vec<V> = Vec::new();
    if found.entries.is_empty() {
        rows.push(forms::note(
            k,
            "Nothing yet. Every answer to a question is kept here.",
        ));
    } else if !found.chain_ok {
        rows.push(forms::error(
            k,
            "This history does not match its record: a line may have been changed or removed.",
        ));
    }
    for entry in &found.entries {
        let said = format!(
            "{}, {}",
            decided(entry),
            conversations::when(entry.at, cx.app.now, &cx.app.zone)
        );
        rows.push(
            row_of(cx, action(&entry.kind))
                .hint(Hint::Rich(revealed(k, &named(&entry.target))))
                .control(words(&said, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
        );
    }
    Some(forms::group(k, "history", "Approval history", rows))
}

/// `Secrets`: the names of what the bot types into a page, Remove for each, and a direct Add form.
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
    let add_open = cx.app.forms.is_open(&cx.key("secret-add-open"));
    if add_open {
        let bot_id = cx.bot.id.clone();
        let b1 = bot_id.clone();
        let b2 = bot_id.clone();
        let b3 = bot_id.clone();
        let b4 = bot_id.clone();
        let b5 = bot_id.clone();
        let value_key = cx.key("secret-value");
        let mut card = col()
            .key(cx.key("secret-add-form"))
            .pad(SPACE_3)
            .gap(PART_GAP)
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .child(words("Add secret", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Name", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(cx.app, k, &cx.key("secret-name"), "Secret name", "")
                            .placeholder("portal_password")
                            .max_len(64)
                            .on_submit(move |app: &mut App, _| submit_secret_form(app, &b1))
                            .build(cx.ui)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Site", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(cx.app, k, &cx.key("secret-site"), "Secret site", "")
                            .placeholder("example.com")
                            .on_submit(move |app: &mut App, _| submit_secret_form(app, &b2))
                            .build(cx.ui)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Value", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::secret_field(
                            k,
                            &cx.key("secret-value"),
                            "Secret value",
                            &cx.app.bot_settings.secret_value,
                            move |app: &mut App, _, new| {
                                app.bot_settings.secret_value.clear();
                                app.bot_settings.secret_value.push_str(new);
                                app.forms.touch(&value_key);
                            },
                        )
                        .placeholder("Stored in Keychain; never shown again")
                        .on_submit(move |app: &mut App, _| submit_secret_form(app, &b3))
                        .build(cx.ui)
                        .w_full(),
                    ),
            );
        if let Some(err) = cx
            .app
            .bot_settings
            .secret_error
            .as_deref()
            .or_else(|| cx.app.state.pages.saves.error(&cx.key("secret-put")))
        {
            card = card.child(forms::error(k, err));
        }
        card = card.child(forms::actions(vec![
            forms::action(
                k,
                cx.key("secret-cancel"),
                "Cancel",
                Kind::Ghost,
                true,
                true,
            )
            .on_press(move |app: &mut App| close_secret_form(app, &b5)),
            forms::action(
                k,
                cx.key("secret-save"),
                "Save secret",
                Kind::Primary,
                true,
                true,
            )
            .on_press(move |app: &mut App| submit_secret_form(app, &b4)),
        ]));
        rows.push(col().pad_xy(0.0, SPACE_2).child(card));
    } else {
        let id = cx.bot.id.clone();
        rows.push(
            forms::actions(vec![
                forms::action(
                    k,
                    cx.key("secret-add"),
                    "Add secret",
                    Kind::Fill,
                    true,
                    true,
                )
                .on_press(move |app: &mut App| open_secret_form(app, &id)),
            ])
            .pad_xy(0.0, SPACE_2),
        );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_secret_payload_normalizes_site_and_rejects_bad_inputs() {
        let val = format!("pw-{}", 9001);
        let payload = put_secret_payload(
            "b1",
            "portal_pass",
            "https://portal.example.net/login",
            &val,
        )
        .expect("valid secret");
        assert_eq!(
            payload,
            json!({
                "bot": "b1",
                "name": "portal_pass",
                "site": "portal.example.net",
                "value": val,
            })
        );
        assert!(put_secret_payload("b1", "bad name", "example.com", &val).is_err());
        assert!(put_secret_payload("b1", "ok", "not a host", &val).is_err());
        assert!(put_secret_payload("b1", "ok", "example.com", "").is_err());
        assert!(put_secret_payload("b1", "ok", "example.com", "line1\nline2").is_err());

        let mut buf = format!("temp-{}", 77);
        forms::wipe_string(&mut buf);
        assert!(buf.is_empty());
    }
}
