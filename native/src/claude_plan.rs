//! Claude by the person's own subscription: Claude Code as they have it, connected over ACP, on
//! the first run's card, in Settings and in a bot's Engine. What is missing is said with one
//! button for each step Bate may take. The sign-in is not one of them: the person signs in to
//! Claude Code themselves, in Terminal, and Bate neither starts that nor sees it.

use crate::app::App;
use crate::bot_settings_engine::{Preview, adapter_facts};
use crate::controls::words;
use crate::first_run::{FIRST_BOT, FIRST_MESSAGE};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::state::{Bot, Composed};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{El, col};

type V = El<App>;

/// What the choice is called, wherever it is offered.
pub const CHOICE: &str = "Claude Code on this Mac, with your own Claude plan";

/// What the service says of `claude` and the program that connects it (`claude_code`).
const FOUND: &str = "shell:claude-code";
/// The keys of the changes.
const CHECK: &str = "shell:claude-plan:check";
const PREVIEW: &str = "shell:claude-plan:preview";
const INSTALL: &str = "shell:claude-plan:install";
const CREATE: &str = "shell:claude-plan:create";
const DISK: &str = "shell:claude-plan:disk";
const AGENT: &str = "shell:claude-plan:agent";
const NAMED: &str = "shell:claude-plan:named";

const DOCS: &str = "https://code.claude.com/docs/en/setup";

#[derive(Debug, Default, Deserialize)]
struct Found {
    claude: Option<String>,
    command: Option<Vec<String>>,
    adapter: Option<Adapter>,
}

#[derive(Debug, Default, Deserialize)]
struct Adapter {
    name: String,
    version: Option<String>,
}

/// Where the setting up has got to.
#[derive(Debug, Clone)]
enum Step {
    /// The programs are looked for again before anything is changed.
    Check,
    Create,
    /// The bot, and whether it was made for this.
    Disk(String, bool),
    Agent(String, bool),
    Name(String),
}

#[derive(Debug, Default)]
pub struct Page {
    /// The bot being set up; `None`: one is made.
    bot: Option<String>,
    step: Option<Step>,
    /// The whole disk was confirmed for a bot that is not made yet.
    disk: bool,
    error: Option<String>,
}

/// The window asks what is on this Mac. Asked again whenever a place that offers the choice is
/// opened, and by "Check again".
pub fn look(app: &mut App) {
    app.watch(Resource::new(FOUND, "claude_code", json!({}), &[]));
}

/// Whether `agent` is Claude Code behind its adapter.
pub fn is_claude(agent: &[String]) -> bool {
    agent.first().is_some_and(|program| {
        ["claude-agent-acp", "claude-code-acp"]
            .iter()
            .any(|a| program.rsplit('/').next() == Some(a))
    })
}

fn outcome(app: &App, key: &str) -> Option<Result<Value, String>> {
    let saves = &app.state.pages.saves;
    if saves.busy(key) {
        return None;
    }
    if let Some(why) = saves.error(key) {
        return Some(Err(why.to_owned()));
    }
    saves.output(key).cloned().map(Ok)
}

fn go(app: &mut App, step: Step, key: &str, command: &str, fields: Value) {
    app.shell.claude_plan.step = Some(step);
    app.state.pages.saves.clear(key);
    app.state.pages.saves.forget_output(key);
    app.run(key, command, fields, &[]);
}

/// The next step of the setting up, when the one before has gone. An install that ended is
/// followed by a new look.
pub fn after_lines(app: &mut App) {
    if outcome(app, INSTALL).is_some_and(|done| done.is_ok()) {
        app.state.pages.saves.forget_output(INSTALL);
        app.state.pages.saves.forget_output(PREVIEW);
        look(app);
    }
    let Some(step) = app.shell.claude_plan.step.clone() else {
        return;
    };
    let key = match &step {
        Step::Check => CHECK,
        Step::Create => CREATE,
        Step::Disk(..) => DISK,
        Step::Agent(..) => AGENT,
        Step::Name(_) => NAMED,
    };
    let Some(done) = outcome(app, key) else {
        return;
    };
    let done = match done {
        Ok(done) => done,
        Err(why) => return stop(app, why),
    };
    match step {
        Step::Check => {
            let found: Found = serde_json::from_value(done).unwrap_or_default();
            look(app);
            if found.claude.is_none() || found.command.is_none() {
                return stop(
                    app,
                    "Something is still missing: see the steps above.".into(),
                );
            }
            match app.shell.claude_plan.bot.clone() {
                Some(bot) => allow_disk(app, bot, false),
                None => go(
                    app,
                    Step::Create,
                    CREATE,
                    "create_bot",
                    json!({"name": FIRST_BOT.name}),
                ),
            }
        }
        Step::Create => match done["bot"]["id"].as_str() {
            Some(bot) => allow_disk(app, bot.to_owned(), true),
            None => stop(app, "The service did not say which bot it made.".into()),
        },
        Step::Disk(bot, new) => {
            let command = app
                .state
                .pages
                .value::<Found>(FOUND)
                .and_then(|f| f.command);
            let fields = json!({"bot": bot, "command": command});
            go(app, Step::Agent(bot, new), AGENT, "set_agent", fields);
        }
        Step::Agent(bot, true) => {
            let fields = json!({"bot": bot, "instructions": FIRST_BOT.purpose,
                "avatar": FIRST_BOT.avatar});
            go(app, Step::Name(bot), NAMED, "set_bot", fields);
        }
        Step::Agent(bot, false) => finish(app, &bot, false),
        Step::Name(bot) => finish(app, &bot, true),
    }
}

fn allow_disk(app: &mut App, bot: String, new: bool) {
    let fields = json!({"bot": bot, "wholeDisk": true});
    go(app, Step::Disk(bot, new), DISK, "set_disk_access", fields);
}

fn finish(app: &mut App, bot: &str, new: bool) {
    app.shell.claude_plan = Page::default();
    app.open(bot);
    if new {
        app.state.compose = Some(Composed {
            text: FIRST_MESSAGE.to_owned(),
            editing: None,
        });
    }
}

fn stop(app: &mut App, why: String) {
    app.shell.claude_plan.step = None;
    app.shell.claude_plan.error = Some(why);
}

/// Checks again, then sets `bot` (or a new one) on Claude Code and opens its chat.
fn start(app: &mut App, bot: Option<String>) {
    let page = &mut app.shell.claude_plan;
    page.bot = bot;
    page.error = None;
    go(app, Step::Check, CHECK, "claude_code", json!({}));
}

fn paragraph(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// One step: what it is, what is so, and its buttons.
fn step(k: &Tokens, what: &str, said: &str) -> V {
    col()
        .gap(SPACE_1)
        .child(words(what, SIZE_UI, LEADING, k.fg).weight(500))
        .child(paragraph(k, said))
}

fn button(k: &Tokens, key: &str, words_of: &str, kind: Kind, enabled: bool) -> V {
    forms::action(k, key.to_owned(), words_of, kind, true, enabled)
}

/// The program that connects Claude Code: installed, or one button that says what would be
/// fetched and one that fetches it.
fn adapter_step(app: &App, k: &Tokens, found: &Found) -> V {
    const WHAT: &str = "The program that connects it";
    if found.command.is_some() {
        return step(k, WHAT, "It is on this Mac.");
    }
    let name = found
        .adapter
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let saves = &app.state.pages.saves;
    let preview = saves
        .output(PREVIEW)
        .and_then(|v| serde_json::from_value::<Preview>(v.clone()).ok());
    let version = found.adapter.as_ref().and_then(|a| a.version.as_ref());
    let mut out = step(
        k,
        WHAT,
        "Claude Code is connected to Bate by another program, claude-agent-acp, which is not on \
         this Mac. Bate can fetch it into its own folder.",
    );
    match preview {
        None => {
            out = out.child(forms::actions(vec![
                button(
                    k,
                    "claude-plan-look",
                    "Install the adapter…",
                    Kind::Fill,
                    !saves.busy(PREVIEW),
                )
                .on_press(move |app: &mut App| {
                    app.run(PREVIEW, "preview_agent", json!({"name": name}), &[]);
                }),
            ]));
        }
        Some(preview) => {
            for fact in adapter_facts(&preview) {
                out = out.child(paragraph(k, &fact));
            }
            if let Some(why) = &preview.missing {
                out = out.child(forms::error(k, why));
            }
            let ready = preview.missing.is_none() && !saves.busy(INSTALL);
            let shown = preview.version.clone();
            out = out.child(forms::actions(vec![
                button(
                    k,
                    "claude-plan-install",
                    "Download and install",
                    Kind::Primary,
                    ready,
                )
                .on_press(move |app: &mut App| {
                    app.run(
                        INSTALL,
                        "install_agent",
                        json!({"name": name, "version": shown}),
                        &[],
                    );
                }),
            ]));
        }
    }
    if version.is_some() {
        out = out.child(paragraph(
            k,
            "Bate's own copy is installed but was not found.",
        ));
    }
    for why in [PREVIEW, INSTALL].iter().filter_map(|key| saves.error(key)) {
        out = out.child(forms::error(k, why));
    }
    out
}

/// The steps to a bot on Claude Code, for `bot`, or for one that is made.
pub fn steps(app: &App, k: &Tokens, bot: Option<&Bot>) -> V {
    let mut out = col().key("claude-plan").gap(SPACE_3);
    let Some(found) = app.state.pages.value::<Found>(FOUND) else {
        return out.child(match app.state.pages.error(FOUND) {
            Some(why) => forms::error(k, why),
            None => paragraph(k, "Looking on this Mac…"),
        });
    };
    out = out.child(match &found.claude {
        Some(at) => step(k, "Claude Code", &format!("It is on this Mac: {at}")),
        None => step(
            k,
            "Claude Code",
            &format!(
                "It is not on this Mac. Install it from Anthropic, as {DOCS} says, then press \
                 Check again."
            ),
        ),
    });
    out = out.child(adapter_step(app, k, &found));
    out = out.child(step(
        k,
        "Sign in",
        "Do this yourself: open Terminal, run claude and sign in with your own account. Bate \
         never starts that, and never sees or keeps your sign-in.",
    ));

    let uses = bot.is_some_and(|b| b.agent.as_deref().is_some_and(is_claude));
    let allowed = bot.map_or(app.shell.claude_plan.disk, |b| b.whole_disk);
    let mut disk = step(
        k,
        "Whole disk",
        if allowed {
            "Allowed. Bate's permissions reach only what Claude Code asks Bate for."
        } else {
            "Claude Code and your sign-in are outside the bot's folder, so its bot runs with your \
             whole disk, outside Bate's folder and network limits. Bate's permissions then reach \
             only what Claude Code asks Bate for."
        },
    );
    if !allowed {
        let id = bot.map(|b| b.id.clone());
        disk = disk.child(forms::actions(vec![
            button(
                k,
                "claude-plan-disk",
                "Allow the whole disk",
                Kind::Fill,
                true,
            )
            .on_press(move |app: &mut App| match &id {
                Some(bot) => {
                    let fields = json!({"bot": bot, "wholeDisk": true});
                    app.run(DISK, "set_disk_access", fields, &[]);
                }
                None => app.shell.claude_plan.disk = true,
            }),
        ]));
    }
    out = out.child(disk);

    let page = &app.shell.claude_plan;
    let ready = found.claude.is_some() && found.command.is_some() && allowed;
    let mut buttons =
        vec![button(k, "claude-plan-check", "Check again", Kind::Fill, true).on_press(look)];
    if !uses {
        let id = bot.map(|b| b.id.clone());
        let words_of = match (&id, app.state.bots.is_empty()) {
            (Some(_), _) => "Use Claude Code",
            (None, true) => "Make your first bot",
            (None, false) => "Make a bot",
        };
        buttons.push(
            button(
                k,
                "claude-plan-start",
                words_of,
                Kind::Primary,
                ready && page.step.is_none(),
            )
            .on_press(move |app: &mut App| start(app, id.clone())),
        );
    }
    out = out.child(forms::actions(buttons));
    if let Some(why) = &page.error {
        out = out.child(forms::error(k, why));
    }
    out
}
