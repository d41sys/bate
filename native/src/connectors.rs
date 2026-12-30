//! The Connectors page of Add-ons: the connectors of every bot in one list (is each on, does it
//! work, who has it), add to more bots in one step, and the list of connectors Bate offers
//! (`Connectors.tsx`, `addons.ts`).

use crate::addons::{self, Flow, made_by, summary_text};
use crate::app::App;
use crate::brand_icons::{BrandNamespace, brand_mark};
use crate::catalog::{self, Action};
use crate::controls::{kit_cx_check, mono, words};
use crate::forms::{self, Kind};
use crate::sheet::{self, Content, Item, Step, Who};
use crate::state::Bot;
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Align, Cx, El, MenuItem, col, rich, row, span, wrap_row};
use weft_kit::{Check, Checkbox};

type V = El<App>;

/// Where the outcome of what a row does is kept.
const ACT: &str = "addons:connectors:act";

// The fields of the sheet of a new connector.
const NAME: &str = "addons:sheet:name";
const REACHED: &str = "addons:sheet:type";
const URL: &str = "addons:sheet:url";
const COMMAND: &str = "addons:sheet:command";
const ARGS: &str = "addons:sheet:args";
const ENV: &str = "addons:sheet:env";
const HEADERS: &str = "addons:sheet:headers";
const OAUTH: &str = "addons:sheet:oauth";
const CLIENT_ID: &str = "addons:sheet:client_id";
const CHOOSE: &str = "addons:sheet:choose";
const TOKEN: &str = "addons:sheet:token";

#[derive(Debug, Default)]
pub struct Page {
    /// The key typed for the connector that is being added. It is wiped when the sheet closes.
    pub token: String,
}

/// How a connector is reached.
#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Http {
        url: String,
        headers: Vec<(String, String)>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
}

/// A connector as one bot has it (`Connector` in `types.ts`). `raw` is what the service said: what
/// is sent back leaves out the fields that are the service's to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Connector {
    pub name: String,
    pub enabled: bool,
    pub transport: Transport,
    pub oauth: bool,
    pub client_id: Option<String>,
    pub signed_in: bool,
    pub error: Option<String>,
    pub health: Option<String>,
    pub consecutive_failures: u32,
    pub retry_after_ms: Option<i64>,
    pub tools: Option<u64>,
    pub tool_names: Vec<String>,
    pub blocked: Vec<String>,
    pub read_only: Vec<String>,
    pub to_confirm: Vec<String>,
    pub raw: Value,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

fn kv_map(v: &Value) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = v
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_owned())))
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

fn kv_object(pairs: &[(String, String)]) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in pairs {
        map.insert(k.clone(), Value::String(v.clone()));
    }
    Value::Object(map)
}

fn is_http_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '!' | '#'
                | '$'
                | '%'
                | '&'
                | '\''
                | '*'
                | '+'
                | '-'
                | '.'
                | '^'
                | '_'
                | '`'
                | '|'
                | '~'
        )
}

/// Parses multiline `KEY=VALUE` environment entries, ignoring blank lines.
/// Trims spaces/tabs around keys and rejects empty keys, whitespace/`=`/control characters in
/// keys, and NUL/CR/LF characters in values.
pub fn parse_env_lines(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if raw_line.contains(['\0', '\r']) {
            return Err(format!(
                "Line {line_no}: control characters (NUL/CR/LF) are not allowed"
            ));
        }
        if raw_line.trim_matches([' ', '\t']).is_empty() {
            continue;
        }
        let Some((raw_key, value)) = raw_line.split_once('=') else {
            return Err(format!("Line {line_no}: expected KEY=VALUE"));
        };
        let key = raw_key.trim_matches([' ', '\t']);
        if key.is_empty() {
            return Err(format!(
                "Line {line_no}: environment variable name is empty"
            ));
        }
        if key
            .chars()
            .any(|c| c.is_whitespace() || c == '=' || c.is_control())
        {
            return Err(format!(
                "Line {line_no}: invalid environment variable name `{key}`"
            ));
        }
        if let Some(existing) = pairs.iter_mut().find(|(k, _)| k.as_str() == key) {
            existing.1 = value.to_owned();
        } else {
            pairs.push((key.to_owned(), value.to_owned()));
        }
    }
    Ok(pairs)
}

/// Parses multiline `Header: Value` HTTP header entries, ignoring blank lines.
/// Validates HTTP header token name characters and rejects empty names or control characters.
pub fn parse_header_lines(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if raw_line.contains(['\0', '\r']) {
            return Err(format!(
                "Line {line_no}: control characters are not allowed in headers"
            ));
        }
        if raw_line.trim_matches([' ', '\t']).is_empty() {
            continue;
        }
        let Some((raw_name, raw_value)) = raw_line.split_once(':') else {
            return Err(format!("Line {line_no}: expected Header: Value"));
        };
        let name = raw_name.trim_matches([' ', '\t']);
        if name.is_empty() {
            return Err(format!("Line {line_no}: header name is empty"));
        }
        if !name.chars().all(is_http_token_char) {
            return Err(format!("Line {line_no}: invalid header name `{name}`"));
        }
        let value = raw_value.trim_matches([' ', '\t']);
        if value.chars().any(char::is_control) {
            return Err(format!(
                "Line {line_no}: header value contains control characters"
            ));
        }
        if let Some(existing) = pairs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            *existing = (name.to_owned(), value.to_owned());
        } else {
            pairs.push((name.to_owned(), value.to_owned()));
        }
    }
    Ok(pairs)
}

/// Formats `(key, value)` pairs as one `key{sep}value` line each.
pub fn format_kv_lines(pairs: &[(String, String)], sep: &str) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}{sep}{v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Summarises configured key/value pairs using key names only so values are never exposed.
pub fn masked_kv_summary(pairs: &[(String, String)]) -> Option<String> {
    if pairs.is_empty() {
        return None;
    }
    const SHOWN: usize = 3;
    let keys: Vec<&str> = pairs.iter().take(SHOWN).map(|(k, _)| k.as_str()).collect();
    let rest = pairs.len().saturating_sub(SHOWN);
    let list = if rest > 0 {
        format!("{}, +{rest} more", keys.join(", "))
    } else {
        keys.join(", ")
    };
    let noun = if pairs.len() == 1 { "entry" } else { "entries" };
    Some(format!("{} {noun} ({list})", pairs.len()))
}

fn transport_kv_summary(t: &Transport) -> Option<String> {
    match t {
        Transport::Stdio { env, .. } => masked_kv_summary(env).map(|s| format!("Environment: {s}")),
        Transport::Http { headers, .. } => {
            masked_kv_summary(headers).map(|s| format!("Headers: {s}"))
        }
    }
}

fn transport_of(v: &Value) -> Option<Transport> {
    match v["type"].as_str()? {
        "http" => Some(Transport::Http {
            url: v["url"].as_str()?.to_owned(),
            headers: kv_map(&v["headers"]),
        }),
        "stdio" => Some(Transport::Stdio {
            command: v["command"].as_str()?.to_owned(),
            args: strings(&v["args"]),
            env: kv_map(&v["env"]),
        }),
        _ => None,
    }
}

impl Connector {
    pub fn from_value(v: &Value) -> Option<Connector> {
        Some(Connector {
            name: v["name"].as_str()?.to_owned(),
            enabled: v["enabled"].as_bool().unwrap_or(false),
            transport: transport_of(&v["transport"])?,
            oauth: v["oauth"].as_bool().unwrap_or(false),
            client_id: v["clientId"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            signed_in: v["signedIn"].as_bool().unwrap_or(false),
            error: v["error"].as_str().map(str::to_owned),
            health: v["health"].as_str().map(str::to_owned),
            consecutive_failures: v["consecutiveFailures"].as_u64().unwrap_or(0) as u32,
            retry_after_ms: v["retryAfterMs"].as_i64(),
            tools: v["tools"].as_u64(),
            tool_names: strings(&v["toolNames"]),
            blocked: strings(&v["blocked"]),
            read_only: strings(&v["readOnly"]),
            to_confirm: strings(&v["toConfirm"]),
            raw: v.clone(),
        })
    }

    /// The address or the program with its arguments.
    pub fn address(&self) -> String {
        address(&self.transport)
    }

    /// What `set_connector` takes: the output-only fields are left out.
    pub fn sent(&self) -> Value {
        let mut v = self.raw.clone();
        if let Some(o) = v.as_object_mut() {
            for gone in [
                "error",
                "health",
                "consecutiveFailures",
                "retryAfterMs",
                "tools",
                "toolNames",
                "blocked",
                "readOnly",
                "toConfirm",
                "signedIn",
            ] {
                o.remove(gone);
            }
            if self.oauth
                && let Some(id) = self
                    .client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                o.insert("clientId".to_owned(), Value::String(id.to_owned()));
            } else {
                o.remove("clientId");
            }
        }
        if let Some(transport) = v.get_mut("transport").and_then(Value::as_object_mut) {
            match &self.transport {
                Transport::Http { headers, .. } => {
                    if headers.is_empty() {
                        transport.remove("headers");
                    } else {
                        transport.insert("headers".to_owned(), kv_object(headers));
                    }
                }
                Transport::Stdio { env, .. } => {
                    if env.is_empty() {
                        transport.remove("env");
                    } else {
                        transport.insert("env".to_owned(), kv_object(env));
                    }
                }
            }
        }
        v
    }
}

fn address(t: &Transport) -> String {
    match t {
        Transport::Http { url, .. } => url.clone(),
        Transport::Stdio { command, args, .. } => std::iter::once(command.as_str())
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Whether the bundle it belongs to is switched off, which no retry changes.
fn of_bundle_off(c: &Connector) -> bool {
    c.health.as_deref() == Some("switched_off")
}

/// Whether a connector is enabled and currently in a failed, degraded, or open-circuit state
/// that warrants a manual `retry_connector` action.
pub fn needs_retry(c: &Connector) -> bool {
    c.enabled
        && !of_bundle_off(c)
        && (c.error.is_some()
            || matches!(c.health.as_deref(), Some("degraded" | "open" | "failed")))
}

/// What a connector's line says: off, failed to load (and why), waiting for the sign-in, working
/// (the engine loaded it), or no problem reported. An installed agent reports nothing, so it is
/// never said to work.
pub fn state(c: &Connector, agent: bool) -> (String, bool) {
    if !c.enabled {
        return ("Off".to_owned(), false);
    }
    if of_bundle_off(c) {
        return ("Off: its bundle is switched off".to_owned(), false);
    }
    if let Some(why) = &c.error {
        return (format!("Could not start: {why}"), true);
    }
    match c.health.as_deref() {
        Some("open") => return ("Disconnected (circuit open)".to_owned(), true),
        Some("failed") => return ("Disconnected (failed)".to_owned(), true),
        Some("degraded") => return ("Degraded connection".to_owned(), true),
        Some("half_open") => return ("Reconnecting…".to_owned(), false),
        _ => {}
    }
    if c.oauth && !c.signed_in {
        return ("On, but not signed in".to_owned(), true);
    }
    if agent {
        return ("On; the agent does not report".to_owned(), false);
    }
    if let Some(n) = c.tools {
        return (
            format!("Working, {}", addons::counted(n as usize, "tool", "tools")),
            false,
        );
    }
    ("On, no problem reported".to_owned(), false)
}

/// A tool of a connector for one bot, to switch to blocked.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// By the model's name, `<connector>__<tool>`.
    pub name: String,
    pub own: String,
    pub blocked: bool,
    pub marked: bool,
}

/// The tools its engine listed and those blocked (a blocked one may not be listed yet), each with
/// its own name and whether the connector marks it read-only.
pub fn tools(c: &Connector) -> Vec<Tool> {
    let mut names: Vec<String> = c.tool_names.iter().chain(&c.blocked).cloned().collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| Tool {
            own: name.chars().skip(c.name.chars().count() + 2).collect(),
            blocked: c.blocked.contains(&name),
            marked: c.read_only.contains(&name),
            name,
        })
        .collect()
}

/// How many copies of a connector need a look.
fn to_look_at(copies: &[&Connector]) -> usize {
    copies.iter().filter(|c| state(c, false).1).count()
}

/// What a connector may do, one line each, as shown before it is added.
pub fn may(c: &Connector) -> Vec<String> {
    vec![
        match &c.transport {
            Transport::Http { url, .. } => format!(
                "The bot calls the server at {url}: what it sends a tool goes there.{}",
                if c.oauth {
                    " The server signs you in."
                } else {
                    ""
                }
            ),
            Transport::Stdio { .. } => format!(
                "Runs {} on this Mac, in the bot's folder, while the bot works.",
                c.address()
            ),
        },
        "Every tool it offers asks you first, until you answer Always for that tool.".to_owned(),
    ]
}

/// What the form of a new connector holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub name: String,
    pub stdio: bool,
    pub url: String,
    pub command: String,
    pub args: String,
    pub env: String,
    pub headers: String,
    pub oauth: bool,
    pub client_id: String,
    /// The key pasted for a server that takes one (`token` of an entry of Bate's list).
    pub token: String,
}

impl Form {
    /// The form a connector of Bate's list fills in: its address or program, and nothing of the
    /// person's own. A line is left to type in what `fill` names.
    pub fn of_listed(e: &Value) -> Form {
        let name = e["name"].as_str().unwrap_or_default().to_owned();
        match transport_of(&e["transport"]) {
            Some(Transport::Stdio { command, args, env }) => Form {
                name,
                stdio: true,
                url: String::new(),
                command,
                args: args.join("\n")
                    + if e["fill"].as_array().is_some_and(|f| !f.is_empty()) {
                        "\n"
                    } else {
                        ""
                    },
                env: format_kv_lines(&env, "="),
                headers: String::new(),
                oauth: false,
                client_id: String::new(),
                token: String::new(),
            },
            Some(Transport::Http { url, headers }) => Form {
                name,
                stdio: false,
                url,
                command: String::new(),
                args: String::new(),
                env: String::new(),
                headers: format_kv_lines(&headers, ": "),
                oauth: e["oauth"].as_bool().unwrap_or(false),
                client_id: e["clientId"].as_str().unwrap_or_default().to_owned(),
                token: String::new(),
            },
            None => Form::blank(),
        }
    }

    pub fn blank() -> Form {
        Form {
            name: String::new(),
            stdio: false,
            url: String::new(),
            command: String::new(),
            args: String::new(),
            env: String::new(),
            headers: String::new(),
            oauth: false,
            client_id: String::new(),
            token: String::new(),
        }
    }

    /// The connector it describes: each line of the arguments is one argument, so none is split
    /// at a space.
    pub fn connector(&self) -> Connector {
        let transport = if self.stdio {
            let mut t = json!({
                "type": "stdio",
                "command": self.command.trim(),
                "args": self.args.split('\n').filter(|l| !l.is_empty()).collect::<Vec<_>>(),
            });
            if let Ok(env) = parse_env_lines(&self.env)
                && !env.is_empty()
            {
                t["env"] = kv_object(&env);
            }
            t
        } else {
            let mut t = json!({"type": "http", "url": self.url.trim()});
            let mut headers = parse_header_lines(&self.headers).unwrap_or_default();
            let token = self.token.trim();
            if !token.is_empty() {
                headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
            }
            if !headers.is_empty() {
                t["headers"] = kv_object(&headers);
            }
            t
        };
        let oauth = !self.stdio && self.oauth;
        let mut raw = json!({
            "name": self.name.trim(),
            "enabled": true,
            "transport": transport,
            "oauth": oauth,
        });
        let client_id = self.client_id.trim();
        if oauth && !client_id.is_empty() {
            raw["clientId"] = json!(client_id);
        }
        Connector::from_value(&raw).expect("a form makes a connector")
    }

    /// What the page's own checks of the form's boxes ask for: a name of `a-z`, `0-9`, `_` and `-`
    /// (at most 40), an address, or a program, plus valid optional environment/headers/client ID.
    pub fn valid(&self) -> bool {
        let name = self.name.trim();
        let named = !name.is_empty()
            && name.chars().count() <= 40
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        let reached = if self.stdio {
            !self.command.trim().is_empty()
        } else {
            let url = self.url.trim();
            url.split_once("://").is_some_and(|(scheme, rest)| {
                (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                    && !rest.is_empty()
            })
        };
        let extras = if self.stdio {
            parse_env_lines(&self.env).is_ok()
        } else {
            parse_header_lines(&self.headers).is_ok()
                && (!self.oauth || !self.client_id.chars().any(char::is_control))
        };
        named && reached && extras
    }
}

fn form(app: &App) -> Form {
    Form {
        name: app.forms.value(NAME, "").to_owned(),
        stdio: app.forms.value(REACHED, "http") == "stdio",
        url: app.forms.value(URL, "").to_owned(),
        command: app.forms.value(COMMAND, "").to_owned(),
        args: app.forms.value(ARGS, "").to_owned(),
        env: app.forms.value(ENV, "").to_owned(),
        headers: app.forms.value(HEADERS, "").to_owned(),
        oauth: app.forms.is_open(OAUTH),
        client_id: app.forms.value(CLIENT_ID, "").to_owned(),
        token: app.connectors.token.clone(),
    }
}

fn fill_form(app: &mut App, f: &Form) {
    app.forms.set(NAME, &f.name);
    app.forms
        .set(REACHED, if f.stdio { "stdio" } else { "http" });
    app.forms.set(URL, &f.url);
    app.forms.set(COMMAND, &f.command);
    app.forms.set(ARGS, &f.args);
    app.forms.set(ENV, &f.env);
    app.forms.set(HEADERS, &f.headers);
    app.forms.set_open(OAUTH, f.oauth);
    app.forms.set(CLIENT_ID, &f.client_id);
}

/// What opened the sheet.
#[derive(Debug, Clone)]
pub enum Ask {
    /// A new connector, filled in from an entry of Bate's list when there is one.
    New { listed: Option<Value> },
    /// A connector one bot has, to add to more.
    Copy {
        connector: Box<Connector>,
        from: String,
        has: Vec<String>,
    },
    /// A connector, to remove from the bots that have it.
    Remove { name: String, users: Vec<String> },
}

/// The page is shown: what it needs is asked for (`State::watch`, keys start `addons:list:`).
pub fn enter(app: &mut App) -> Vec<String> {
    addons::watch_lists(
        app,
        "connectors",
        "list_connectors",
        &["connectors_changed"],
    );
    catalog::watch(app, "connectors");
    Vec::new()
}

/// What each bot has, as typed connectors.
fn lists(app: &App) -> (Vec<(String, Vec<Connector>)>, addons::Lists) {
    let raw = addons::lists(app, "connectors", "connectors");
    let typed = raw
        .lists
        .iter()
        .map(|(bot, items)| {
            (
                bot.clone(),
                items.iter().filter_map(Connector::from_value).collect(),
            )
        })
        .collect();
    (typed, raw)
}

fn has_name(app: &App, bot: &str, name: &str) -> bool {
    app.state
        .pages
        .get(&addons::list_key("connectors", bot))
        .and_then(|v| v["connectors"].as_array())
        .is_some_and(|l| l.iter().any(|c| c["name"] == name))
}

fn bot_of(app: &App, id: &str) -> Option<Bot> {
    app.state.bots.iter().find(|b| b.id == id).cloned()
}

/// What a row does: sent under the page's one key, its words by the list when it fails.
fn act(app: &mut App, command: &str, fields: Value, bot: &str) {
    app.run(
        ACT,
        command,
        fields,
        &[&addons::list_key("connectors", bot)],
    );
}

/// Who a connector goes to: every bot, with what it has already.
fn who(app: &App, c: &Connector, taken: &[String]) -> Who {
    Who {
        legend: "Add for",
        items: app
            .state
            .bots
            .iter()
            .map(|b| Item {
                id: b.id.clone(),
                bot: Some(b.clone()),
                label: b.name.clone(),
                note: if taken.contains(&b.id) {
                    Some("Has it already".to_owned())
                } else if has_name(app, &b.id, &c.name) {
                    Some("Has one of this name: this replaces it".to_owned())
                } else {
                    None
                },
                off: taken.contains(&b.id),
            })
            .collect(),
        ticked: Vec::new(),
        optional: false,
    }
}

fn put(c: &Connector) -> sheet::Steps {
    let sent = c.sent();
    Box::new(move |ids, _| {
        ids.iter()
            .map(|bot| Step {
                who: bot.clone(),
                command: "set_connector",
                fields: json!({"bot": bot, "connector": sent}),
                then: vec![addons::list_key("connectors", bot)],
            })
            .collect()
    })
}

/// What the sheet of `ask` shows.
pub fn sheet(app: &App, ui: &Cx, k: &Tokens, ask: &Ask) -> Option<Content> {
    Some(match ask {
        Ask::New { listed } => {
            let f = form(app);
            let draft = f.connector();
            // A key is one word: a line pasted with it would be another header.
            let valid = f.valid()
                && (token_of(listed.as_ref()).is_none()
                    || !f.token.trim().is_empty()
                        && !f.token.trim().contains(|c: char| c.is_whitespace()));
            Content {
                title: "New connector".to_owned(),
                about: listed
                    .as_ref()
                    .and_then(|e| e["description"].as_str())
                    .map(str::to_owned),
                maker: Some(
                    if listed.is_some() {
                        made_by::CONNECTOR_LIST
                    } else {
                        made_by::TYPED
                    }
                    .to_owned(),
                ),
                author: listed
                    .as_ref()
                    .and_then(|e| e["author"].as_str())
                    .map(str::to_owned),
                facts: Vec::new(),
                may: may(&draft),
                agree: None,
                fields: fields(ui, app, ui, k, listed.as_ref()),
                who: Some(who(app, &draft, &[])),
                action: "Add".to_owned(),
                danger: false,
                status: None,
                blocked: None,
                ready: valid,
                steps: put(&draft),
            }
        }
        Ask::Copy {
            connector,
            from,
            has,
        } => Content {
            title: format!("Add {} to more bots", connector.name),
            about: Some(connector.address()),
            maker: Some(made_by::copy(&addons::bot_name(app, from))),
            author: None,
            facts: if connector.oauth {
                vec!["It signs in on its own for each bot: you sign in once per bot.".to_owned()]
            } else {
                Vec::new()
            },
            may: may(connector),
            agree: None,
            fields: Vec::new(),
            who: Some(who(app, connector, has)),
            action: "Add".to_owned(),
            danger: false,
            status: None,
            blocked: None,
            ready: true,
            steps: put(connector),
        },
        Ask::Remove { name, users } => {
            let name = name.clone();
            Content {
                title: format!("Remove {name}"),
                about: Some("This removes the connector from each bot ticked: its saved address, headers and environment, the sign-in if it has one, and the Always answers given for its tools. The server or program itself is not touched.".to_owned()),
                maker: None,
                author: None,
                facts: Vec::new(),
                may: Vec::new(),
                agree: None,
                fields: Vec::new(),
                who: Some(Who {
                    legend: "Remove from",
                    items: users
                        .iter()
                        .map(|id| Item {
                            id: id.clone(),
                            bot: bot_of(app, id),
                            label: addons::bot_name(app, id),
                            note: None,
                            off: false,
                        })
                        .collect(),
                    ticked: users.clone(),
                    optional: false,
                }),
                action: "Remove".to_owned(),
                danger: true,
                status: None,
                blocked: None,
                ready: true,
                steps: Box::new(move |ids, _| {
                    ids.iter()
                        .map(|bot| Step {
                            who: bot.clone(),
                            command: "delete_connector",
                            fields: json!({"bot": bot, "name": name}),
                            then: vec![addons::list_key("connectors", bot)],
                        })
                        .collect()
                }),
            }
        }
    })
}

/// A label over its one box (`.fields.stack label`).
fn labelled(k: &Tokens, label: &str, control: V) -> V {
    col()
        .gap(SPACE_1)
        .child(words(label, SIZE_UI, LEADING, k.fg))
        .child(control)
}

/// The key an entry of Bate's list needs: what its maker calls it, and the page that makes one.
fn token_of(listed: Option<&Value>) -> Option<(&str, &str)> {
    let token = listed?.get("token")?;
    Some((token["name"].as_str()?, token["url"].as_str()?))
}

/// The field for the key, with where it goes and where one is made under it.
fn token_field(cx: &Cx, app: &App, k: &Tokens, name: &str, page: &str, host: &str) -> V {
    let field = forms::secret_field(
        k,
        TOKEN,
        name,
        &app.connectors.token,
        |app: &mut App, _, new| {
            app.connectors.token.clear();
            app.connectors.token.push_str(new);
        },
    )
    .on_submit(|app: &mut App, _: &mut weft::Act| sheet::go(app))
    .build(cx);
    col().gap(SPACE_1).child(labelled(k, name, field)).child(
        rich([
            span(format!(
                "Kept in the Keychain and sent only to {host}: the bot never sees it. "
            )),
            span("Make one").color(k.accent).underline().link(page),
        ])
        .key("addons:sheet:token:about")
        .font_size(SIZE_SMALL)
        .line_height(LEADING_SMALL)
        .color(k.fg_muted)
        .on_link(|_: &mut App, act, url| crate::app::open_link(act, url)),
    )
}

/// The fields a new connector has of its own.
fn fields(cx: &Cx, app: &App, ui: &Cx, k: &Tokens, listed: Option<&Value>) -> Vec<(f32, f32, V)> {
    let f = form(app);
    let mut out: Vec<(f32, f32, V)> = Vec::new();
    let fill: Vec<String> = listed.map(|e| strings(&e["fill"])).unwrap_or_default();
    if !fill.is_empty() {
        out.push((
            SPACE_2,
            SPACE_2,
            rich([
                span("Fill in before you add it:").weight(WEIGHT_STRONG),
                span(format!(" {}.", fill.join("; "))),
            ])
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
        ));
    }
    let submit = |app: &mut App, _: &mut weft::Act| sheet::go(app);
    out.push((
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Name",
            forms::field(app, k, NAME, "Name", "")
                .max_len(40)
                .on_submit(submit)
                .build(cx),
        ),
    ));
    // How the server is reached is known, and it wants one thing.
    if let Some((name, page)) = token_of(listed) {
        let host = (f.url.split("://").nth(1))
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default();
        out.push((SPACE_3, SPACE_3, token_field(cx, app, k, name, page, host)));
        return out;
    }
    out.push((
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Reached",
            forms::select(
                app,
                ui,
                REACHED,
                "Reached",
                &[("http", "over the web"), ("stdio", "by running a program")],
                if f.stdio { "stdio" } else { "http" },
                |app, v| app.forms.set(REACHED, v),
            ),
        ),
    ));
    if f.stdio {
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Program",
                forms::field(app, k, COMMAND, "Program", "")
                    .placeholder("npx")
                    .on_submit(submit)
                    .build(cx),
            ),
        ));
        out.push((
            0.0,
            0.0,
            row().child(
                forms::action(k, CHOOSE, "Choose file…", Kind::Fill, false, true).on_press_with(
                    |_: &mut App, act| {
                        act.open_panel(PROGRAM_PANEL, weft::OpenOptions::new());
                    },
                ),
            ),
        ));
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Arguments, one on each line",
                forms::area(app, k, ARGS, "Arguments, one on each line", "", 3).build(cx),
            ),
        ));
        out.push((
            SPACE_1,
            SPACE_2,
            words(
                "Do not type a password or key here: other programs on this Mac can read a \
                 program's arguments. Put it under Environment.",
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ),
        ));
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Environment, KEY=VALUE on each line",
                forms::area(app, k, ENV, "Environment, KEY=VALUE on each line", "", 3).build(cx),
            ),
        ));
        if let Err(why) = parse_env_lines(&f.env) {
            out.push((SPACE_1, SPACE_2, addons::small_error(k, &why)));
        }
    } else {
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Address",
                forms::field(app, k, URL, "Address", "")
                    .placeholder("https://example.com/mcp")
                    .on_submit(submit)
                    .build(cx),
            ),
        ));
        out.push((
            SPACE_3,
            SPACE_3,
            sheet_checkbox(k, OAUTH, "The server signs me in", f.oauth),
        ));
        if f.oauth || !f.client_id.is_empty() {
            out.push((
                SPACE_3,
                SPACE_3,
                labelled(
                    k,
                    "Client ID (optional)",
                    forms::field(app, k, CLIENT_ID, "Client ID (optional)", "")
                        .placeholder("app-client-id")
                        .on_submit(submit)
                        .build(cx),
                ),
            ));
        }
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Headers, Header: Value on each line",
                forms::area(
                    app,
                    k,
                    HEADERS,
                    "Headers, Header: Value on each line",
                    "",
                    3,
                )
                .build(cx),
            ),
        ));
        if let Err(why) = parse_header_lines(&f.headers) {
            out.push((SPACE_1, SPACE_2, addons::small_error(k, &why)));
        }
    }
    out
}

/// A checkbox that is only part of a form, with its words, powered by [`weft_kit::Checkbox`].
fn sheet_checkbox(k: &Tokens, key: &str, label: &str, on: bool) -> V {
    let toggle = key.to_owned();
    kit_cx_check(k, |cx| {
        Checkbox::new(key.to_owned(), label)
            .state(if on { Check::On } else { Check::Off })
            .on_change(move |app: &mut App, _, _| app.forms.toggle(&toggle))
            .build(cx)
    })
}

/// The row of a connector, one for each name and address the bots have alike.
fn row_id(rows: &[addons::Placed<Connector>], at: usize) -> String {
    let row = &rows[at];
    let same = rows.iter().filter(|r| r.name == row.name).count();
    if same == 1 {
        row.name.clone()
    } else {
        format!("{}@{}", row.name, row.users[0].1.address())
    }
}

fn toggle_enabled(c: &Connector, bot: &str) -> impl Fn(&mut App) + 'static {
    let mut sent = c.sent();
    sent["enabled"] = json!(!c.enabled);
    let bot = bot.to_owned();
    move |app: &mut App| {
        act(
            app,
            "set_connector",
            json!({"bot": bot, "connector": sent}),
            &bot,
        )
    }
}

/// The lines a connector has for one bot: its switch, how it is, what it asks of the person, its
/// sign-in and its tools.
fn for_bot(app: &App, k: &Tokens, rid: &str, bot: &str, c: &Connector) -> V {
    let agent = app
        .state
        .bots
        .iter()
        .find(|b| b.id == bot)
        .is_some_and(|b| b.agent.is_some());
    let name = addons::bot_name(app, bot);
    let (said, problem) = state(c, agent);
    let key = format!("connector-{rid}-{bot}");
    let small = |key: String, label: &str, shown: &str| addons::button(k, key, label, shown);
    // What can be done for the bot is at the end of its row.
    let mut ends = Vec::new();
    if needs_retry(c) {
        let (retry_bot, retry_name) = (bot.to_owned(), c.name.clone());
        let label = format!("Retry {} for {name}", c.name);
        ends.push(
            small(format!("{key}-retry"), &label, "Retry").on_press(move |app: &mut App| {
                act(
                    app,
                    "retry_connector",
                    json!({"bot": retry_bot, "name": retry_name}),
                    &retry_bot,
                )
            }),
        );
    }
    let sign_key = format!("addons:connectors:signin:{bot}:{}", c.name);
    if c.oauth {
        let (bot, cname) = (bot.to_owned(), c.name.clone());
        ends.push(if c.signed_in {
            small(format!("{key}-signout"), "Sign out", "Sign out").on_press(
                move |app: &mut App| {
                    act(
                        app,
                        "sign_out_connector",
                        json!({"bot": bot, "name": cname}),
                        &bot,
                    )
                },
            )
        } else {
            let sign_key = sign_key.clone();
            small(format!("{key}-signin"), "Sign in", "Sign in").on_press(move |app: &mut App| {
                app.sign_in(
                    &sign_key,
                    "sign_in_connector",
                    json!({"bot": bot, "name": cname}),
                )
            })
        });
    }
    let mut parts = vec![
        // With a long name or a narrow window the buttons go under it.
        wrap_row()
            .w_full()
            .gap(SPACE_3)
            .line_gap(SPACE_2)
            .align(Align::Center)
            .child(
                addons::bot_switch(
                    k,
                    format!("{key}-on"),
                    &name,
                    c.enabled,
                    true,
                    toggle_enabled(c, bot),
                )
                .shrink(0.0),
            )
            .child(
                if problem {
                    addons::inline_error(k, &said)
                } else {
                    addons::inline(k, &said)
                }
                .w(0.0)
                .min_w(CONTROL_W_SHORT)
                .grow(1.0),
            )
            .children((!ends.is_empty()).then(|| row().gap(SPACE_2).shrink(0.0).children(ends))),
    ];
    if !c.to_confirm.is_empty() {
        let skip = c.name.chars().count() + 2;
        let names: Vec<String> = c
            .to_confirm
            .iter()
            .map(|t| t.chars().skip(skip).collect())
            .collect();
        let n = c.to_confirm.len();
        let label = format!(
            "Confirm {n} read-only {} of {} for {name}",
            if n == 1 { "tool" } else { "tools" },
            c.name
        );
        let (tools, bot) = (c.to_confirm.clone(), bot.to_owned());
        parts.push(
            row()
                .w_full()
                .gap(SPACE_3)
                .align(Align::Center)
                .child(
                    addons::inline(
                        k,
                        &format!(
                            "Marked read-only by the connector, its own claim. They ask until you confirm: {}",
                            names.join(", ")
                        ),
                    )
                    .w(0.0)
                    .grow(1.0),
                )
                .child(small(format!("{key}-confirm"), &label, "Confirm").on_press(
                    move |app: &mut App| {
                        act(
                            app,
                            "confirm_read_tools",
                            json!({"bot": bot, "tools": tools}),
                            &bot,
                        )
                    },
                )),
        );
    }
    if let Some(failure) = forms::failure(app, k, &sign_key) {
        parts.push(col().w_full().child(failure));
    }
    // An installed agent runs the tools itself: they do not pass through Bate to be blocked.
    let listed = tools(c);
    if !agent && !listed.is_empty() {
        parts.push(
            addons::details(
                app,
                k,
                &format!("addons:connectors:open:{rid}:{bot}:tools"),
                &tools_summary(&listed),
                vec![summary_text(k, &tools_summary(&listed))],
                || {
                    vec![addons::inner_rows(
                        listed
                            .iter()
                            .map(|t| tool_row(k, &key, &name, c, t, bot))
                            .collect(),
                    )]
                },
            )
            .w_full(),
        );
    }
    addons::inner_line(parts)
}

fn tools_summary(tools: &[Tool]) -> String {
    let marked = tools.iter().filter(|t| t.marked).count();
    let blocked = tools.iter().filter(|t| t.blocked).count();
    let mut s = addons::counted(tools.len(), "tool", "tools");
    if marked > 0 {
        s += &format!(", {marked} marked read-only");
    }
    if blocked > 0 {
        s += &format!(", {blocked} blocked");
    }
    s
}

fn tool_row(k: &Tokens, key: &str, bot_name: &str, c: &Connector, t: &Tool, bot: &str) -> V {
    let said = if t.blocked {
        "Blocked: the bot is not offered it and cannot call it"
    } else if t.marked {
        "Marked read-only by the connector: its own claim"
    } else {
        "Not marked read-only"
    };
    let (tool, now, bot) = (t.name.clone(), t.blocked, bot.to_owned());
    let _ = c;
    addons::inner_line(vec![
        addons::what_of(vec![
            row()
                .child(
                    row()
                        .pad_xy(SPACE_1, 0.0)
                        .radius(RADIUS_S)
                        .fill(k.bg_soft_2)
                        .child(mono(&t.own, SIZE_SMALL, LEADING, k.fg).selectable()),
                )
                // A run of the mono font in a line of the page's text makes the line a pixel taller.
                .min_h(LEADING + 1.0)
                .align(Align::Center),
            addons::small(k, said),
        ])
        .key(format!("{key}-tool-{}", t.name)),
        addons::switch(
            k,
            format!("{key}-block-{}", t.name),
            &format!("Block {} for {bot_name}", t.own),
            "Blocked",
            t.blocked,
            move |app: &mut App| {
                act(
                    app,
                    "block_tool",
                    json!({"bot": bot, "tool": tool, "blocked": !now}),
                    &bot,
                )
            },
        ),
    ])
}

pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let (typed, raw) = lists(app);
    let bots = app.state.bots.len();
    let rows_of = addons::placed(
        &typed,
        |c| c.name.clone(),
        |c| format!("{}\u{0}{}\u{0}{}", c.name, c.raw["transport"], c.oauth),
    );
    let mut flow = Flow::new();
    addons::head(
        &mut flow,
        k,
        "Installed",
        vec![
            forms::action(
                k,
                "connectors-new",
                "New connector…",
                Kind::Fill,
                true,
                true,
            )
            .on_press(|app: &mut App| {
                fill_form(app, &Form::blank());
                sheet::open(app, sheet::Ask::Connector(Ask::New { listed: None }));
            }),
        ],
    );
    if rows_of.is_empty() {
        flow.p(addons::note(
            k,
            if raw.loading {
                "Loading…"
            } else {
                "No connectors yet."
            },
        ));
    }
    let mut tiles = Vec::new();
    for (at, r) in rows_of.iter().enumerate() {
        let rid = row_id(&rows_of, at);
        let first = &r.users[0].1;
        let copies: Vec<&Connector> = r.users.iter().map(|(_, c)| c).collect();
        let on: Vec<String> = (r.users.iter())
            .filter(|(_, c)| c.enabled)
            .map(|(b, _)| addons::bot_name(app, b))
            .collect();
        let on: Vec<&str> = on.iter().map(String::as_str).collect();
        let (text, problems) = (addons::on_for(&on, bots), to_look_at(&copies));
        let users: Vec<String> = r.users.iter().map(|(b, _)| b.clone()).collect();
        let (copy, from, name) = (first.clone(), r.users[0].0.clone(), r.name.clone());
        let has = users.clone();
        let menu = addons::row_menu(
            app,
            cx,
            k,
            &format!("connector-{rid}"),
            &r.name,
            vec![
                MenuItem::new("Add to bots…").on_press(move |app: &mut App| {
                    sheet::open(
                        app,
                        sheet::Ask::Connector(Ask::Copy {
                            connector: Box::new(copy.clone()),
                            from: from.clone(),
                            has: has.clone(),
                        }),
                    )
                }),
                MenuItem::new("Remove…").on_press(move |app: &mut App| {
                    sheet::open(
                        app,
                        sheet::Ask::Connector(Ask::Remove {
                            name: name.clone(),
                            users: users.clone(),
                        }),
                    )
                }),
            ],
        );
        let buttons = vec![menu];
        let mut summary_parts = vec![summary_text(k, &text)];
        if problems > 0 {
            summary_parts.push(addons::inline_error(k, &format!(", {problems} to look at")));
        }
        let inside = addons::details(
            app,
            k,
            &format!("addons:connectors:open:{rid}"),
            &if problems > 0 {
                format!("{text}, {problems} to look at")
            } else {
                text.clone()
            },
            summary_parts,
            || {
                vec![addons::inner_rows(
                    r.users
                        .iter()
                        .map(|(bot, c)| for_bot(app, k, &rid, bot, c))
                        .collect(),
                )]
            },
        );
        let mut lines = vec![addons::small_code(k, &first.address())];
        if let Some(meta) = transport_kv_summary(&first.transport) {
            lines.push(addons::small(k, &meta));
        }
        tiles.push(addons::tile(
            k,
            format!("connector-{rid}"),
            addons::tile_line(
                addons::what_with_icon(
                    k,
                    brand_mark(k, BrandNamespace::Connector, &r.name, &r.name),
                    &r.name,
                    lines,
                ),
                buttons,
            ),
            vec![inside],
        ));
    }
    flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
    catalog::add(
        cx,
        &mut flow,
        app,
        k,
        ("connectors", None),
        |e| {
            let address = transport_of(&e["transport"]).map(|t| address(&t));
            let mut lines = vec![addons::small_code(k, &address.unwrap_or_default())];
            lines.push(read_from(
                k,
                e["name"].as_str().unwrap_or_default(),
                e["home"].as_str().unwrap_or_default(),
            ));
            lines
        },
        |e| {
            let entry = e.clone();
            Some(Action {
                label: "Add…".to_owned(),
                run: Box::new(move |app: &mut App| {
                    fill_form(app, &Form::of_listed(&entry));
                    sheet::open(
                        app,
                        sheet::Ask::Connector(Ask::New {
                            listed: Some(entry.clone()),
                        }),
                    )
                }),
            })
        },
    );
    if let Some(why) = page_error(app, k) {
        flow.p(why);
    }
    flow.col()
}

/// What the panel that picks the program of a connector is asked for (`App::file_chosen`).
pub const PROGRAM_PANEL: &str = "connector-program";

/// The program was chosen in the panel: its path is what the field of the form says.
pub fn chose_program(app: &mut App, path: &std::path::Path) {
    app.forms.set(COMMAND, &path.to_string_lossy());
}

/// `Read from <a>`: the maker's page of the catalog's entry `name`, a link that opens in the
/// browser (`read-from-<name>/link-0`).
fn read_from(k: &Tokens, name: &str, home: &str) -> V {
    rich([
        span("Read from ").color(k.fg_muted),
        span(home.to_owned()).color(k.accent).underline().link(home),
    ])
    .key(format!("read-from-{name}"))
    .font_size(SIZE_SMALL)
    .line_height(LEADING_SMALL)
    .selectable()
    .on_link(|_: &mut App, act, url| crate::app::open_link(act, url))
}

/// What failed on this page: a change a row made, the list of a bot that would not load, the
/// catalog that could not be read.
fn page_error(app: &App, k: &Tokens) -> Option<V> {
    let message = app
        .state
        .pages
        .saves
        .error(ACT)
        .map(str::to_owned)
        .or_else(|| catalog::failure(app, "connectors"))
        .or_else(|| lists(app).1.error)?;
    Some(addons::error_line(k, &message).key("addons-error"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_env_lines_accepts_valid_entries_and_ignores_blanks() {
        let parsed = parse_env_lines(
            "\n  API_KEY =secret=with=equals\n\t\nREGION=eu-west-1\nEMPTY=\nREGION=us-east-1\n",
        )
        .unwrap();
        assert_eq!(
            parsed,
            vec![
                ("API_KEY".to_owned(), "secret=with=equals".to_owned()),
                ("REGION".to_owned(), "us-east-1".to_owned()),
                ("EMPTY".to_owned(), String::new()),
            ]
        );
        assert_eq!(parse_env_lines("   \n\t\n").unwrap(), Vec::new());
    }

    #[test]
    fn parse_env_lines_rejects_malformed_keys_and_control_chars() {
        for bad in [
            "NO_EQUALS",
            "=value",
            "   =value",
            "BAD KEY=1",
            "BAD\tKEY=1",
            "BAD\x07KEY=1",
            "KEY=val\0rest",
            "KEY=val\rrest",
            "KEY=val\r",
            "KEY\x0b=val",
        ] {
            assert!(parse_env_lines(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn parse_header_lines_accepts_valid_headers_and_dedups_case_insensitively() {
        let parsed = parse_header_lines(
            "\nAuthorization: Bearer tok-123\n  X-Url : https://example.com:8443/path  \nX-Empty:\nauthorization: Bearer tok-456\n",
        )
        .unwrap();
        assert_eq!(
            parsed,
            vec![
                ("authorization".to_owned(), "Bearer tok-456".to_owned()),
                (
                    "X-Url".to_owned(),
                    "https://example.com:8443/path".to_owned()
                ),
                ("X-Empty".to_owned(), String::new()),
            ]
        );
        assert_eq!(parse_header_lines("").unwrap(), Vec::new());
    }

    #[test]
    fn parse_header_lines_rejects_invalid_names_and_control_chars() {
        for bad in [
            "MissingColon",
            ": value",
            "   : value",
            "Bad Header: value",
            "Bad/Header: value",
            "Bad(Header): value",
            "Bad=Header: value",
            "X-NonAscii-\u{00e9}: value",
            "X-Ctrl\x07: value",
            "X-Header: bad\rvalue",
            "X-Header: bad\r",
            "X-Header: bad\0value",
            "X-Header: bad\x1bvalue",
            "X-Header: bad\tvalue",
        ] {
            assert!(
                parse_header_lines(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn pasted_connector_entries_accept_crlf_line_endings() {
        assert_eq!(
            parse_env_lines("REGION=eu\r\n\r\nMODE=dry\r\n").unwrap(),
            [
                ("REGION".to_owned(), "eu".to_owned()),
                ("MODE".to_owned(), "dry".to_owned()),
            ]
        );
        assert_eq!(
            parse_header_lines("X-Team: orchard\r\n\r\nX-Mode: dry\r\n").unwrap(),
            [
                ("X-Team".to_owned(), "orchard".to_owned()),
                ("X-Mode".to_owned(), "dry".to_owned()),
            ]
        );
    }

    #[test]
    fn format_kv_lines_round_trips_env_and_headers() {
        let env = vec![
            ("API_KEY".to_owned(), "val-1".to_owned()),
            ("REGION".to_owned(), "eu-west-1".to_owned()),
        ];
        let env_text = format_kv_lines(&env, "=");
        assert_eq!(env_text, "API_KEY=val-1\nREGION=eu-west-1");
        assert_eq!(parse_env_lines(&env_text).unwrap(), env);

        let headers = vec![
            ("Authorization".to_owned(), "Bearer tok".to_owned()),
            ("X-Team".to_owned(), "orchard".to_owned()),
        ];
        let hdr_text = format_kv_lines(&headers, ": ");
        assert_eq!(hdr_text, "Authorization: Bearer tok\nX-Team: orchard");
        assert_eq!(parse_header_lines(&hdr_text).unwrap(), headers);
        assert_eq!(format_kv_lines(&[], "="), "");
    }

    #[test]
    fn masked_kv_summary_hides_values_and_truncates_long_lists() {
        assert_eq!(masked_kv_summary(&[]), None);
        let one = vec![("API_KEY".to_owned(), "super-secret-value-999".to_owned())];
        let s1 = masked_kv_summary(&one).unwrap();
        assert_eq!(s1, "1 entry (API_KEY)");
        assert!(!s1.contains("super-secret-value-999"));

        let two = vec![
            ("API_KEY".to_owned(), "tok-a".to_owned()),
            ("REGION".to_owned(), "tok-b".to_owned()),
        ];
        let s2 = masked_kv_summary(&two).unwrap();
        assert_eq!(s2, "2 entries (API_KEY, REGION)");
        assert!(!s2.contains("tok-a") && !s2.contains("tok-b"));

        let four = vec![
            ("A".to_owned(), "s1".to_owned()),
            ("B".to_owned(), "s2".to_owned()),
            ("C".to_owned(), "s3".to_owned()),
            ("D".to_owned(), "s4".to_owned()),
        ];
        let s4 = masked_kv_summary(&four).unwrap();
        assert_eq!(s4, "4 entries (A, B, C, +1 more)");
        for secret in ["s1", "s2", "s3", "s4"] {
            assert!(!s4.contains(secret));
        }
    }

    #[test]
    fn connector_parses_and_serializes_env_headers_and_client_id() {
        let stdio = Connector::from_value(&json!({
            "name": "tracker",
            "enabled": true,
            "transport": {
                "type": "stdio",
                "command": "tracker-mcp",
                "args": ["--stdio"],
                "env": {"REGION": "eu", "API_KEY": "secret-val"}
            },
            "tools": 2,
            "toolNames": ["tracker__list"],
            "error": null
        }))
        .unwrap();
        assert_eq!(
            stdio.transport,
            Transport::Stdio {
                command: "tracker-mcp".to_owned(),
                args: vec!["--stdio".to_owned()],
                env: vec![
                    ("API_KEY".to_owned(), "secret-val".to_owned()),
                    ("REGION".to_owned(), "eu".to_owned()),
                ],
            }
        );
        assert_eq!(stdio.client_id, None);
        let sent_stdio = stdio.sent();
        assert!(sent_stdio.get("tools").is_none());
        assert!(sent_stdio.get("clientId").is_none());
        assert_eq!(
            sent_stdio["transport"]["env"],
            json!({"API_KEY": "secret-val", "REGION": "eu"})
        );
        let summary = transport_kv_summary(&stdio.transport).unwrap();
        assert_eq!(summary, "Environment: 2 entries (API_KEY, REGION)");
        assert!(!summary.contains("secret-val"));

        let http = Connector::from_value(&json!({
            "name": "docs",
            "enabled": true,
            "transport": {
                "type": "http",
                "url": "https://docs.example.net/mcp",
                "headers": {"Authorization": "Bearer secret-tok", "X-Team": "orchard"}
            },
            "oauth": true,
            "clientId": "docs-app-id",
            "signedIn": true
        }))
        .unwrap();
        assert_eq!(http.client_id.as_deref(), Some("docs-app-id"));
        assert_eq!(
            http.transport,
            Transport::Http {
                url: "https://docs.example.net/mcp".to_owned(),
                headers: vec![
                    ("Authorization".to_owned(), "Bearer secret-tok".to_owned()),
                    ("X-Team".to_owned(), "orchard".to_owned()),
                ],
            }
        );
        let sent_http = http.sent();
        assert!(sent_http.get("signedIn").is_none());
        assert_eq!(sent_http["clientId"], json!("docs-app-id"));
        assert_eq!(
            sent_http["transport"]["headers"],
            json!({"Authorization": "Bearer secret-tok", "X-Team": "orchard"})
        );
        let hdr_summary = transport_kv_summary(&http.transport).unwrap();
        assert_eq!(hdr_summary, "Headers: 2 entries (Authorization, X-Team)");
        assert!(!hdr_summary.contains("secret-tok"));
    }

    #[test]
    fn form_builds_set_connector_payload_and_omits_empty_extras() {
        let plain = Form {
            name: "weather".to_owned(),
            stdio: false,
            url: "https://weather.example.net/mcp".to_owned(),
            ..Form::blank()
        };
        assert!(plain.valid());
        let plain_sent = plain.connector().sent();
        assert!(plain_sent["transport"].get("headers").is_none());
        assert!(plain_sent.get("clientId").is_none());

        let with_http_extras = Form {
            name: "docs".to_owned(),
            stdio: false,
            url: "https://docs.example.net/mcp".to_owned(),
            headers: "X-Team: orchard\nAuthorization: Bearer tok".to_owned(),
            oauth: true,
            client_id: "my-client-id".to_owned(),
            ..Form::blank()
        };
        assert!(with_http_extras.valid());
        let http_sent = with_http_extras.connector().sent();
        assert_eq!(http_sent["clientId"], json!("my-client-id"));
        assert_eq!(
            http_sent["transport"]["headers"],
            json!({"Authorization": "Bearer tok", "X-Team": "orchard"})
        );

        let with_stdio_env = Form {
            name: "files".to_owned(),
            stdio: true,
            command: "npx".to_owned(),
            args: "files-mcp\n--root".to_owned(),
            env: "API_KEY=secret-1\nMODE=strict".to_owned(),
            ..Form::blank()
        };
        assert!(with_stdio_env.valid());
        let stdio_sent = with_stdio_env.connector().sent();
        assert_eq!(
            stdio_sent["transport"]["env"],
            json!({"API_KEY": "secret-1", "MODE": "strict"})
        );
        assert!(stdio_sent.get("clientId").is_none());

        let invalid_env = Form {
            env: "BAD LINE".to_owned(),
            ..with_stdio_env
        };
        assert!(!invalid_env.valid());

        let invalid_hdr = Form {
            headers: "Bad Header: val".to_owned(),
            ..with_http_extras.clone()
        };
        assert!(!invalid_hdr.valid());

        let invalid_client_id = Form {
            client_id: "bad\nid".to_owned(),
            ..with_http_extras
        };
        assert!(!invalid_client_id.valid());
    }

    fn http_form(url: &str) -> Form {
        Form {
            name: "my_connector".to_owned(),
            stdio: false,
            url: url.to_owned(),
            ..Form::blank()
        }
    }

    #[test]
    fn http_connector_form_requires_http_or_https_scheme() {
        for ok in [
            "http://localhost:8080/mcp",
            "https://example.com/mcp",
            "HTTP://example.com",
            "HTTPS://example.com/path",
        ] {
            assert!(http_form(ok).valid(), "{ok} should be valid");
        }
        for bad in [
            "file:///etc/passwd",
            "javascript://alert(1)",
            "ftp://example.com/file",
            "ssh://host/repo",
            "https://",
            "http://   ",
            "example.com/mcp",
            "",
        ] {
            assert!(!http_form(bad).valid(), "{bad} should be rejected");
        }
    }

    #[test]
    fn needs_retry_tracks_errors_and_circuit_health_and_sent_strips_health_fields() {
        let open = Connector::from_value(&json!({
            "name": "tracker",
            "enabled": true,
            "transport": {"type": "http", "url": "https://tracker.example.net/mcp"},
            "health": "open",
            "consecutiveFailures": 3,
            "retryAfterMs": 1234567890
        }))
        .expect("connector");
        assert!(needs_retry(&open));
        assert_eq!(
            state(&open, false),
            ("Disconnected (circuit open)".into(), true)
        );
        let sent = open.sent();
        assert!(sent.get("health").is_none());
        assert!(sent.get("consecutiveFailures").is_none());
        assert!(sent.get("retryAfterMs").is_none());

        let disabled = Connector::from_value(&json!({
            "name": "tracker",
            "enabled": false,
            "transport": {"type": "http", "url": "https://tracker.example.net/mcp"},
            "error": "timed out",
            "health": "failed"
        }))
        .expect("connector");
        assert!(!needs_retry(&disabled));

        let healthy = Connector::from_value(&json!({
            "name": "tracker",
            "enabled": true,
            "transport": {"type": "http", "url": "https://tracker.example.net/mcp"},
            "health": "healthy",
            "tools": 2
        }))
        .expect("connector");
        assert!(!needs_retry(&healthy));
    }
}
