//! A call said in words: what it did, what it is doing, or what it was to do. Only a call that
//! came back without an error is said as done.

use crate::chat::{Call, Doing, Json, Part, aim, target};

/// The most of a call's words a shut line holds, in characters.
const LINE_CHARS: usize = 200;

/// The Apple apps (PROTOCOL.md, Apple apps).
const APPS: [&str; 7] = [
    "messages",
    "mail",
    "notes",
    "reminders",
    "calendar",
    "contacts",
    "shortcuts",
];

/// A call under Bate's own names: the one place that knows the others. The service stores a call
/// of Bate's bridge as `bate__<tool>`, an installed agent names it `mcp__bate__<tool>` after
/// Bate's server, and its own tools its own way (`agentcore/src/cli.rs`). `None`: the permission
/// prompt of an agent, which is no call of its own.
pub fn own_name<'a>(tool: &'a str, args: &'a Json) -> Option<(&'a str, &'a Json)> {
    if let Some(lent) = tool
        .strip_prefix("mcp__bate__")
        .or_else(|| tool.strip_prefix("bate__"))
    {
        // The Apple apps come through one tool, which names the app.
        return match (lent, args.get("tool"), args.get("args")) {
            ("approve", ..) => None,
            ("apple", Some(Json::String(app)), Some(args)) if APPS.contains(&app.as_str()) => {
                Some((app, args))
            }
            _ => Some((lent, args)),
        };
    }
    let tool = match tool.strip_prefix("mcp__").unwrap_or(tool) {
        "Bash" | "bash" => "run",
        "Read" => "read",
        "Write" | "write_document" => "write",
        "Edit" | "MultiEdit" | "NotebookEdit" => "edit",
        "Grep" | "grep" => "search",
        "Glob" | "glob" | "LS" | "ls" => "find_files",
        "WebFetch" | "webfetch" => "web_fetch",
        "WebSearch" | "websearch" => "web_search",
        other => other,
    };
    Some((tool, args))
}

/// The verbs and the thing of a kind of call that acts on something, for when its arguments name
/// nothing: "Read a file".
fn nameless(tool: &str) -> Option<Phrase> {
    let file = "a file";
    Some(match tool {
        "run" | "execute" => phrase("Ran", "Running", "run", "a command"),
        "read" => phrase("Read", "Reading", "read", file),
        "write" => phrase("Wrote", "Writing", "write", file),
        "edit" => phrase("Edited", "Editing", "edit", file),
        "delete" => phrase("Deleted", "Deleting", "delete", file),
        "move" => phrase("Moved", "Moving", "move", file),
        "fetch" | "web_fetch" => phrase("Opened", "Opening", "open", "a page"),
        _ => return None,
    })
}

/// How far a call has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Done,
    Going,
    /// Not run: the bot waits for the person's answer.
    Waiting,
    /// It failed, or the person refused it.
    Failed,
    /// It never came back.
    Unfinished,
}

/// How far `call` has come. `live`: its turn runs. `asked`: the bot waits for an answer.
pub fn state(call: &Call, live: bool, asked: bool) -> State {
    match (&call.output, call.is_error) {
        (_, Some(true)) => State::Failed,
        (Some(_), _) => State::Done,
        (None, _) if live && asked => State::Waiting,
        (None, _) if live => State::Going,
        (None, _) => State::Unfinished,
    }
}

/// One thing a call does: "Ran `x`", "Running `x`", and after a state's name, "run `x`".
struct Phrase {
    past: String,
    present: String,
    plain: String,
}

fn phrase(past: &str, present: &str, plain: &str, what: &str) -> Phrase {
    let with = |verb: &str| {
        if what.is_empty() {
            verb.to_owned()
        } else {
            format!("{verb} {what}")
        }
    };
    Phrase {
        past: with(past),
        present: with(present),
        plain: with(plain),
    }
}

/// The text of argument `name`, as Bate's engine or an installed agent sends it.
fn arg<'a>(call: &'a Call, name: &str) -> Option<&'a str> {
    [
        call.args.get(name),
        call.args.get("rawInput").and_then(|i| i.get(name)),
    ]
    .into_iter()
    .flatten()
    .find_map(|v| Json::as_str(v).filter(|s| !s.is_empty()))
}

/// What `call` does, or `None` for a tool Bate has no words for.
fn words(call: &Call) -> Option<Phrase> {
    if let Some((connector, tool)) = call.tool.split_once("__") {
        return Some(phrase(
            &format!("Used {connector}:"),
            &format!("Using {connector}:"),
            &format!("use {connector}:"),
            tool,
        ));
    }
    // With nothing to name, such a call is counted, never said as its tool twice over.
    if nameless(&call.tool).is_some() && target(call).is_none() {
        return None;
    }
    let said = match call.tool.as_str() {
        "run" | "execute" => phrase("Ran", "Running", "run", &aim(call)),
        "read" => phrase("Read", "Reading", "read", &aim(call)),
        "write" => phrase("Wrote", "Writing", "write", &aim(call)),
        "edit" => phrase("Edited", "Editing", "edit", &aim(call)),
        "delete" => phrase("Deleted", "Deleting", "delete", &aim(call)),
        "move" => phrase("Moved", "Moving", "move", &aim(call)),
        "apply_patch" => phrase("Applied", "Applying", "apply", "a patch"),
        "fetch" | "web_fetch" => phrase("Opened", "Opening", "open", &aim(call)),
        "search" => {
            let path = arg(call, "path");
            match (arg(call, "pattern").or_else(|| arg(call, "query")), path) {
                (Some(what), _) => {
                    let what = match path {
                        Some(path) => format!("{what} in {path}"),
                        None => what.to_owned(),
                    };
                    phrase("Searched for", "Searching for", "search for", &what)
                }
                (None, path) => phrase("Searched", "Searching", "search", path.unwrap_or("files")),
            }
        }
        "find_files" => {
            let place = arg(call, "path").map_or(String::new(), |p| format!(" in {p}"));
            match arg(call, "pattern") {
                Some(pattern) => phrase(
                    "Looked for files",
                    "Looking for files",
                    "look for files",
                    &format!("{pattern}{place}"),
                ),
                None => phrase("Listed", "Listing", "list", &format!("files{place}")),
            }
        }
        "web_search" => phrase(
            "Searched the web",
            "Searching the web",
            "search the web",
            &arg(call, "query").map_or(String::new(), |q| format!("for {q}")),
        ),
        "make_picture" => {
            let of = arg(call, "prompt").map_or(String::new(), |p| format!(": {p}"));
            phrase("Made", "Making", "make", &format!("a picture{of}"))
        }
        "browser" => browser(call)?,
        "desktop" => match arg(call, "action")? {
            "apps" => phrase("Listed", "Listing", "list", "the open apps"),
            "context" | "look" | "screenshot" => {
                phrase("Looked at", "Looking at", "look at", "an app")
            }
            other => phrase("Used", "Using", "use", &format!("an app: {other}")),
        },
        app if APPS.contains(&app) => apple(call)?,
        "plan" => phrase("Wrote", "Writing", "write", "its plan"),
        "agent" => {
            let task = arg(call, "task").map_or(String::new(), |t| format!(": {t}"));
            phrase("Asked", "Asking", "ask", &format!("a helper{task}"))
        }
        "fan_out" => phrase("Asked", "Asking", "ask", "helpers"),
        "send_file" => phrase("Sent", "Sending", "send", arg(call, "path")?),
        "message_bot" => phrase("Messaged", "Messaging", "message", arg(call, "bot")?),
        "memory_list" | "memory_read" => phrase("Read", "Reading", "read", "its memory"),
        "read_recording" => phrase(
            "Listened to",
            "Listening to",
            "listen to",
            arg(call, "path")?,
        ),
        "memory_write" => phrase("Wrote to", "Writing to", "write to", "its memory"),
        "vault" | "list_peers" | "list_surfaces" | "read_surface" | "browser_vault_fill" => {
            phrase("Used", "Using", "use", &call.tool)
        }
        _ => return None,
    };
    Some(said)
}

fn browser(call: &Call) -> Option<Phrase> {
    let action = arg(call, "action");
    // An installed agent's own browser says only where it went.
    let url = arg(call, "url");
    let said = match action {
        Some("open") | None => phrase("Opened", "Opening", "open", url?),
        Some("open_tab") => phrase("Opened", "Opening", "open", "a tab"),
        Some("look") => phrase("Looked at", "Looking at", "look at", "the page"),
        Some("screenshot") => phrase("Took", "Taking", "take", "a picture of the page"),
        Some("click" | "click_at") => phrase("Clicked", "Clicking", "click", "in the page"),
        Some("type" | "vault_fill") => phrase("Typed", "Typing", "type", "in the page"),
        Some("scroll") => phrase("Scrolled", "Scrolling", "scroll", "the page"),
        Some("press") => phrase(
            "Pressed",
            "Pressing",
            "press",
            &format!("{} in the page", arg(call, "key").unwrap_or("a key")),
        ),
        Some("select") => phrase(
            "Chose",
            "Choosing",
            "choose",
            &format!("{} in the page", arg(call, "option").unwrap_or("an option")),
        ),
        Some("back") => phrase("Went", "Going", "go", "back a page"),
        Some("forward") => phrase("Went", "Going", "go", "forward a page"),
        Some("reload") => phrase("Reloaded", "Reloading", "reload", "the page"),
        Some("wait" | "wait_for") => phrase("Waited", "Waiting", "wait", "for the page"),
        Some("hover") => phrase("Pointed", "Pointing", "point", "at the page"),
        Some("tabs") => phrase("Listed", "Listing", "list", "the browser's tabs"),
        Some("switch_tab") => phrase("Switched", "Switching", "switch", "tabs"),
        Some("close_tab") => phrase("Closed", "Closing", "close", "a tab"),
        Some("page_watch_hash") => phrase("Checked", "Checking", "check", "the page for changes"),
        Some("page_tools") => phrase("Listed", "Listing", "list", "the page's tools"),
        Some("call_page_tool") => phrase(
            "Used",
            "Using",
            "use",
            &format!("the page's tool {}", arg(call, "name").unwrap_or("")),
        ),
        Some(other) => phrase("Used", "Using", "use", &format!("the browser: {other}")),
    };
    Some(said)
}

/// A call of one of the Apple apps (PROTOCOL.md, Apple apps).
fn apple(call: &Call) -> Option<Phrase> {
    let app = call.tool.as_str();
    let thing = match app {
        "messages" => "a message",
        "mail" => "an email",
        "notes" => "a note",
        "reminders" => "a reminder",
        "calendar" => "an event",
        "contacts" => "a contact",
        _ => "a shortcut",
    };
    let named = |base: &str| match arg(call, "title").or_else(|| arg(call, "name")) {
        Some(name) => format!("{base}: {name}"),
        None => base.to_owned(),
    };
    let to = |base: &str| match arg(call, "to") {
        Some(to) => format!("{base} to {to}"),
        None => base.to_owned(),
    };
    let app_name = match app {
        "messages" => "Messages",
        "mail" => "Mail",
        "notes" => "Notes",
        "reminders" => "Reminders",
        "calendar" => "Calendar",
        "contacts" => "Contacts",
        _ => "Shortcuts",
    };
    Some(match arg(call, "action")? {
        "search" => {
            let what = match arg(call, "query") {
                Some(query) => format!("{app_name} for {query}"),
                None => app_name.to_owned(),
            };
            phrase("Searched", "Searching", "search", &what)
        }
        "read" if app == "messages" => phrase("Read", "Reading", "read", "messages"),
        "read" => phrase("Read", "Reading", "read", thing),
        "list" => phrase(
            "Listed",
            "Listing",
            "list",
            match app {
                "calendar" => "calendar events",
                "notes" => "notes",
                "reminders" => "reminders",
                _ => "shortcuts",
            },
        ),
        "draft" => phrase("Wrote", "Writing", "write", &to("an email draft")),
        "send" => phrase("Sent", "Sending", "send", &to(thing)),
        "create" => phrase("Created", "Creating", "create", &named(thing)),
        "edit" => phrase("Edited", "Editing", "edit", &named(thing)),
        "delete" => phrase("Deleted", "Deleting", "delete", &named(thing)),
        "complete" => phrase("Completed", "Completing", "complete", &named(thing)),
        "run" => phrase("Ran", "Running", "run", &named("the shortcut")),
        _ => return None,
    })
}

/// A call's words made safe for a line that is shown shut: characters that hide or reorder
/// are named, and a very long one is cut.
pub fn shut(words: &str) -> String {
    let words = crate::reveal::mark_plain(words);
    match words.char_indices().nth(LINE_CHARS) {
        Some((at, _)) => format!("{}…", &words[..at]),
        None => words,
    }
}

/// `words` for a call at `state`: the state's name comes first, where no cut can hide it.
fn at(state: State, said: Phrase) -> String {
    match state {
        State::Done => said.past,
        State::Going => said.present,
        State::Waiting => format!("Waiting for you: {}", said.plain),
        State::Failed => format!("Failed: {}", said.plain),
        State::Unfinished => format!("Not finished: {}", said.plain),
    }
}

/// What the bot is doing with `call`, as the row of a handover says its newest step.
pub fn doing(call: &Call) -> String {
    match words(call).or_else(|| nameless(&call.tool)) {
        Some(said) => shut(&said.present),
        None => format!("Using {}", call.tool),
    }
}

/// [`doing`] for the newest step the service gives of a bot or a helper.
pub fn now(step: &Doing) -> String {
    let (tool, args) = own_name(&step.tool, &step.args).unwrap_or((&step.tool, &step.args));
    doing(&Call {
        tool: tool.to_owned(),
        args: args.clone(),
        ..Call::default()
    })
}

/// The name of an opened run's line for `call`: a command or a path as it is, what the other
/// tools did in words, and in front of either how it went when it is not done or going.
pub fn line(call: &Call, state: State) -> String {
    if target(call).is_none()
        && let Some(said) = nameless(&call.tool)
    {
        let title = arg(call, "title").filter(|t| !t.eq_ignore_ascii_case(&call.tool));
        return shut(&match title {
            Some(title) if matches!(state, State::Done | State::Going) => title.to_owned(),
            Some(title) => at(state, phrase(title, title, title, "")),
            None => at(state, said),
        });
    }
    let plain = matches!(state, State::Done | State::Going);
    let bare = matches!(
        call.tool.as_str(),
        "run" | "execute" | "read" | "write" | "edit" | "delete" | "move" | "fetch" | "web_search"
    );
    match words(call) {
        Some(said) if !(plain && bare) => shut(&at(state, said)),
        _ => shut(&match state {
            State::Done | State::Going => aim(call).into_owned(),
            State::Waiting => format!("Waiting for you: {}", aim(call)),
            State::Failed => format!("Failed: {}", aim(call)),
            State::Unfinished => format!("Not finished: {}", aim(call)),
        }),
    }
}

/// A run of one call, said with what it acted on: "Wrote notes/plums.md", or for a command that
/// names none, its title. `None` for more calls than one, and for a tool there are no words for;
/// those are counted.
pub fn one_call(parts: &[Part], live: bool, asked: bool) -> Option<String> {
    let mut calls = parts.iter().filter_map(|part| match part {
        Part::Tool(call) => Some(call),
        Part::Thinking { .. } => None,
    });
    let call = calls.next()?;
    if calls.next().is_some() {
        return None;
    }
    let state = state(call, live, asked);
    // An installed agent's command may come with a title and nothing else to name it by.
    let titled = matches!(call.tool.as_str(), "run" | "execute")
        && target(call).is_none()
        && arg(call, "title").is_some();
    match words(call) {
        Some(said) => Some(shut(&at(state, said))),
        None => titled.then(|| line(call, state)),
    }
}
