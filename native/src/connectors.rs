//! The Connectors page of Add-ons: the connectors of every bot in one list (is each on, does it
//! work, who has it), add to more bots in one step, and the list of connectors Bate offers
//! (`Connectors.tsx`, `addons.ts`).

use crate::addons::{self, Flow, made_by, summary_text};
use crate::app::App;
use crate::brand_icons::{BrandNamespace, brand_mark};
use crate::catalog::{self, Action};
use crate::controls::{kit_cx, mono, words};
use crate::forms::{self, Kind};
use crate::sheet::{self, Content, Item, Step, Who};
use crate::state::Bot;
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Align, Cx, El, MenuItem, col, rich, row, span};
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
const OAUTH: &str = "addons:sheet:oauth";
const CHOOSE: &str = "addons:sheet:choose";

#[derive(Debug, Default)]
pub struct Page {
    pub catalog: catalog::State,
}

/// How a connector is reached.
#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Http { url: String },
    Stdio { command: String, args: Vec<String> },
}

/// A connector as one bot has it (`Connector` in `types.ts`). `raw` is what the service said: what
/// is sent back leaves out the fields that are the service's to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Connector {
    pub name: String,
    pub enabled: bool,
    pub transport: Transport,
    pub oauth: bool,
    pub signed_in: bool,
    pub error: Option<String>,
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

fn transport_of(v: &Value) -> Option<Transport> {
    match v["type"].as_str()? {
        "http" => Some(Transport::Http {
            url: v["url"].as_str()?.to_owned(),
        }),
        "stdio" => Some(Transport::Stdio {
            command: v["command"].as_str()?.to_owned(),
            args: strings(&v["args"]),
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
            signed_in: v["signedIn"].as_bool().unwrap_or(false),
            error: v["error"].as_str().map(str::to_owned),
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
                "tools",
                "toolNames",
                "blocked",
                "readOnly",
                "toConfirm",
                "signedIn",
            ] {
                o.remove(gone);
            }
        }
        v
    }
}

fn address(t: &Transport) -> String {
    match t {
        Transport::Http { url } => url.clone(),
        Transport::Stdio { command, args } => std::iter::once(command.as_str())
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// What a connector's line says: off, failed to load (and why), waiting for the sign-in, working
/// (the engine loaded it), or no problem reported. An installed agent reports nothing, so it is
/// never said to work.
pub fn state(c: &Connector, agent: bool) -> (String, bool) {
    if !c.enabled {
        return ("Off".to_owned(), false);
    }
    if let Some(why) = &c.error {
        return (format!("Could not start: {why}"), true);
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

/// The one line of a connector's row, and how many of its copies need a look.
pub fn summary(copies: &[&Connector], bots: usize) -> (String, usize) {
    let on = copies.iter().filter(|c| c.enabled).count();
    (
        addons::on_for(on, copies.len(), bots),
        copies.iter().filter(|c| state(c, false).1).count(),
    )
}

/// What a connector may do, one line each, as shown before it is added.
pub fn may(c: &Connector) -> Vec<String> {
    vec![
        match &c.transport {
            Transport::Http { url } => format!(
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
    pub oauth: bool,
}

impl Form {
    /// The form a connector of Bate's list fills in: its address or program, and nothing of the
    /// person's own. A line is left to type in what `fill` names.
    pub fn of_listed(e: &Value) -> Form {
        let name = e["name"].as_str().unwrap_or_default().to_owned();
        match transport_of(&e["transport"]) {
            Some(Transport::Stdio { command, args }) => Form {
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
                oauth: false,
            },
            Some(Transport::Http { url }) => Form {
                name,
                stdio: false,
                url,
                command: String::new(),
                args: String::new(),
                oauth: e["oauth"].as_bool().unwrap_or(false),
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
            oauth: false,
        }
    }

    /// The connector it describes: each line of the arguments is one argument, so none is split
    /// at a space.
    pub fn connector(&self) -> Connector {
        let transport = if self.stdio {
            json!({"type": "stdio", "command": self.command.trim(),
                "args": self.args.split('\n').filter(|l| !l.is_empty()).collect::<Vec<_>>()})
        } else {
            json!({"type": "http", "url": self.url.trim()})
        };
        let raw = json!({"name": self.name.trim(), "enabled": true, "transport": transport,
            "oauth": !self.stdio && self.oauth});
        Connector::from_value(&raw).expect("a form makes a connector")
    }

    /// What the page's own checks of the form's boxes ask for: a name of `a-z`, `0-9`, `_` and `-`
    /// (at most 40), an address, or a program.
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
        named && reached
    }
}

fn form(app: &App) -> Form {
    Form {
        name: app.forms.value(NAME, "").to_owned(),
        stdio: app.forms.value(REACHED, "http") == "stdio",
        url: app.forms.value(URL, "").to_owned(),
        command: app.forms.value(COMMAND, "").to_owned(),
        args: app.forms.value(ARGS, "").to_owned(),
        oauth: app.forms.is_open(OAUTH),
    }
}

fn fill_form(app: &mut App, f: &Form) {
    app.forms.set(NAME, &f.name);
    app.forms
        .set(REACHED, if f.stdio { "stdio" } else { "http" });
    app.forms.set(URL, &f.url);
    app.forms.set(COMMAND, &f.command);
    app.forms.set(ARGS, &f.args);
    app.forms.set_open(OAUTH, f.oauth);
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
            let draft = form(app).connector();
            let valid = form(app).valid();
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
                fields: fields(app, ui, k, listed.as_ref()),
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

/// The fields a new connector has of its own.
fn fields(app: &App, ui: &Cx, k: &Tokens, listed: Option<&Value>) -> Vec<(f32, f32, V)> {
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
                .on_submit(submit),
        ),
    ));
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
                    .on_submit(submit),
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
                forms::area(app, k, ARGS, "Arguments, one on each line", "", 3),
            ),
        ));
    } else {
        out.push((
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Address",
                forms::field(app, k, URL, "Address", "")
                    .placeholder("https://example.com/mcp")
                    .on_submit(submit),
            ),
        ));
        out.push((
            SPACE_3,
            SPACE_3,
            sheet_checkbox(k, OAUTH, "The server signs me in", f.oauth),
        ));
    }
    out
}

/// A checkbox that is only part of a form, with its words, powered by [`weft_kit::Checkbox`].
fn sheet_checkbox(k: &Tokens, key: &str, label: &str, on: bool) -> V {
    let toggle = key.to_owned();
    kit_cx(k.scheme, |cx| {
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
    let mut parts = vec![
        addons::bot_switch(
            k,
            format!("{key}-on"),
            &name,
            c.enabled,
            true,
            toggle_enabled(c, bot),
        ),
        if problem {
            addons::inline_error(k, &said)
        } else {
            addons::inline(k, &said)
        },
    ];
    if !c.to_confirm.is_empty() {
        let skip = c.name.chars().count() + 2;
        let names: Vec<String> = c
            .to_confirm
            .iter()
            .map(|t| t.chars().skip(skip).collect())
            .collect();
        parts.push(addons::inline(
            k,
            &format!(
                "Marked read-only by the connector, its own claim. They ask until you confirm: {}",
                names.join(", ")
            ),
        ));
        let n = c.to_confirm.len();
        let label = format!(
            "Confirm {n} read-only {} of {} for {name}",
            if n == 1 { "tool" } else { "tools" },
            c.name
        );
        let (tools, bot) = (c.to_confirm.clone(), bot.to_owned());
        parts.push(
            addons::button(k, format!("{key}-confirm"), &label, "Confirm").on_press(
                move |app: &mut App| {
                    act(
                        app,
                        "confirm_read_tools",
                        json!({"bot": bot, "tools": tools}),
                        &bot,
                    )
                },
            ),
        );
    }
    let sign_key = format!("addons:connectors:signin:{bot}:{}", c.name);
    if c.oauth {
        let (bot, cname) = (bot.to_owned(), c.name.clone());
        if c.signed_in {
            parts.push(
                addons::button(k, format!("{key}-signout"), "Sign out", "Sign out").on_press(
                    move |app: &mut App| {
                        act(
                            app,
                            "sign_out_connector",
                            json!({"bot": bot, "name": cname}),
                            &bot,
                        )
                    },
                ),
            );
        } else {
            let sign_key = sign_key.clone();
            parts.push(
                addons::button(k, format!("{key}-signin"), "Sign in", "Sign in").on_press(
                    move |app: &mut App| {
                        app.sign_in(
                            &sign_key,
                            "sign_in_connector",
                            json!({"bot": bot, "name": cname}),
                        )
                    },
                ),
            );
        }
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
        let (text, problems) = summary(&copies, bots);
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
        tiles.push(addons::tile(
            k,
            format!("connector-{rid}"),
            addons::tile_line(
                addons::what_with_icon(
                    k,
                    brand_mark(k, BrandNamespace::Connector, &r.name, &r.name),
                    &r.name,
                    vec![addons::small_code(k, &first.address())],
                ),
                buttons,
            ),
            vec![inside],
        ));
    }
    flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
    catalog::add(
        &mut flow,
        app,
        k,
        "connectors",
        None,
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

    fn http_form(url: &str) -> Form {
        Form {
            name: "my_connector".to_owned(),
            stdio: false,
            url: url.to_owned(),
            command: String::new(),
            args: String::new(),
            oauth: false,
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
}
