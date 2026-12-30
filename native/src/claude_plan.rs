//! Claude by the person's own subscription: Claude Code as they have it, connected over ACP, on
//! the first run's card, in Settings and in a bot's Engine. Four steps, each ticked when it is
//! done and the next one standing out, with one button for what Bate may do. The sign-in is not
//! one of them: the person signs in to Claude Code themselves, in Terminal, and Bate neither
//! starts that nor reads it.

use crate::app::App;
use crate::bot_settings_engine::{Preview, size_text};
use crate::bot_settings_rows::code_span;
use crate::controls::words;
use crate::first_run::{FIRST_BOT, FIRST_MESSAGE};
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Act, Align, El, Justify, col, rich, row, wrap_row};

type V = El<App>;

/// What the choice is called, wherever it is offered.
pub const CHOICE: &str = "Claude Code on this Mac, with your own Claude plan";

/// What the service says of `claude` and the program that connects it (`claude_code`), and of
/// what installing that would fetch (`preview_agent`).
const CHECK: &str = "shell:claude-plan:check";
const PREVIEW: &str = "shell:claude-plan:preview";
/// The keys of the changes.
const INSTALL: &str = "shell:claude-plan:install";
const CREATE: &str = "shell:claude-plan:create";
const AGENT: &str = "shell:claude-plan:agent";
const DISK: &str = "shell:claude-plan:disk";
const NAMED: &str = "shell:claude-plan:named";

/// The program the window installs, as the service names it.
const CONNECTION: &str = "claude-agent-acp";
/// Anthropic's own page about installing Claude Code.
const INSTALL_PAGE: &str = "https://code.claude.com/docs/en/setup";
/// The line that page gives for macOS.
const INSTALL_LINE: &str = "curl -fsSL https://claude.ai/install.sh | bash";
const NODE_PAGE: &str = "https://nodejs.org/en/download";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    claude: Option<String>,
    /// What the person types in Terminal to run it.
    typed: Option<String>,
    version: Option<String>,
    #[serde(default)]
    too_old: bool,
    signed_in: Option<bool>,
    command: Option<Vec<String>>,
    adapter: Option<Adapter>,
    /// The limits of the person's plan as a bot's Claude last reported them.
    #[serde(default)]
    limits: Vec<Limit>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Limit {
    text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Adapter {
    /// The version of a connection on this Mac that is too old to be run.
    old: Option<String>,
}

/// Where the setting up has got to.
#[derive(Debug, Clone)]
enum Step {
    /// The programs are looked for again before anything is changed.
    Check,
    Create,
    /// The bot, and whether it was made for this.
    Agent(String, bool),
    Name(String),
}

#[derive(Debug, Default)]
pub struct Page {
    /// The bot being set up; `None`: one is made.
    bot: Option<String>,
    step: Option<Step>,
    /// Whom the person has allowed the whole disk, not yet applied (`Some(None)`: a new bot).
    allowed: Option<Option<String>>,
    /// The bot made by a setting up that did not finish: the next one goes on with it.
    made: Option<String>,
    /// What was found last, shown while it is looked for again.
    found: Option<Found>,
    /// Why the setting up of the bot (`None`: a new one) stopped.
    error: Option<(Option<String>, String)>,
    /// The word last copied.
    copied: Option<&'static str>,
}

fn latest(app: &App) -> Option<Found> {
    (app.state.pages.saves.output(CHECK))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .or_else(|| app.shell.claude_plan.found.clone())
}

/// The window asks what is on this Mac. Asked again whenever a place that offers the choice is
/// opened, and by "Check again".
pub fn look(app: &mut App) {
    app.shell.claude_plan.found = latest(app);
    app.shell.claude_plan.copied = None;
    for key in [CHECK, PREVIEW, INSTALL, DISK] {
        app.state.pages.saves.clear(key);
    }
    app.state.pages.saves.forget_output(CHECK);
    app.state.pages.saves.forget_output(PREVIEW);
    app.run(CHECK, "claude_code", json!({}), &[]);
}

/// Asks what installing the connection would download, which the service reads from its list on
/// the internet: only while step 2 offers the install.
fn preview(app: &mut App) {
    let saves = &app.state.pages.saves;
    let asked =
        saves.busy(PREVIEW) || saves.output(PREVIEW).is_some() || saves.error(PREVIEW).is_some();
    let offered = |found: Found| installed(&found) && found.command.is_none();
    let checked = app.state.pages.saves.output(CHECK).is_some();
    if !asked && checked && latest(app).is_some_and(offered) {
        app.run(PREVIEW, "preview_agent", json!({"name": CONNECTION}), &[]);
    }
}

/// Whether `agent` is Claude Code behind its adapter.
pub fn is_claude(agent: &[String]) -> bool {
    agent
        .first()
        .is_some_and(|program| program.rsplit('/').next() == Some(CONNECTION))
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
        look(app);
    }
    preview(app);
    let Some(step) = app.shell.claude_plan.step.clone() else {
        return;
    };
    let key = match &step {
        Step::Check => CHECK,
        Step::Create => CREATE,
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
            if !installed(&found) || found.command.is_none() || found.signed_in == Some(false) {
                return stop(
                    app,
                    "Something is still missing: see the steps above.".into(),
                );
            }
            let page = &app.shell.claude_plan;
            let made =
                (page.made.clone()).filter(|made| app.state.bots.iter().any(|b| &b.id == made));
            match (page.bot.clone(), made) {
                (Some(bot), _) => set_engine(app, bot, false),
                (None, Some(made)) => set_engine(app, made, true),
                (None, None) => go(
                    app,
                    Step::Create,
                    CREATE,
                    "create_bot",
                    json!({"name": FIRST_BOT.name}),
                ),
            }
        }
        Step::Create => match done["bot"]["id"].as_str() {
            Some(bot) => {
                app.shell.claude_plan.made = Some(bot.to_owned());
                set_engine(app, bot.to_owned(), true);
            }
            None => stop(app, "The service did not say which bot it made.".into()),
        },
        Step::Agent(bot, true) => {
            let fields = json!({"bot": bot, "instructions": FIRST_BOT.purpose,
                "avatar": FIRST_BOT.avatar});
            go(app, Step::Name(bot), NAMED, "set_bot", fields);
        }
        Step::Agent(bot, false) => finish(app, &bot, false),
        Step::Name(bot) => finish(app, &bot, true),
    }
}

/// Puts `bot` on Claude Code and gives it the whole disk, both or neither.
fn set_engine(app: &mut App, bot: String, new: bool) {
    let command = latest(app).and_then(|f| f.command);
    let fields = json!({"bot": bot, "command": command, "wholeDisk": true});
    go(app, Step::Agent(bot, new), AGENT, "set_agent", fields);
}

fn finish(app: &mut App, bot: &str, new: bool) {
    app.shell.claude_plan = Page {
        found: latest(app),
        ..Page::default()
    };
    app.open(bot);
    if new {
        app.state.compose = Some(FIRST_MESSAGE.to_owned());
    }
}

fn stop(app: &mut App, why: String) {
    let page = &mut app.shell.claude_plan;
    page.step = None;
    page.error = Some((page.bot.clone(), why));
}

/// Checks again, then sets `bot` (or a new one) on Claude Code and opens its chat.
fn start(app: &mut App, bot: Option<String>) {
    let page = &mut app.shell.claude_plan;
    page.bot = bot;
    page.error = None;
    go(app, Step::Check, CHECK, "claude_code", json!({}));
}

fn installed(found: &Found) -> bool {
    found.claude.is_some() && !found.too_old
}

fn paragraph(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

fn button(k: &Tokens, key: &str, words_of: &str, kind: Kind, enabled: bool) -> V {
    forms::action(k, key.to_owned(), words_of, kind, true, enabled)
}

/// Opens `url` in the browser.
fn opens(k: &Tokens, key: &str, words_of: &str, kind: Kind, url: &'static str) -> V {
    button(k, key, words_of, kind, true)
        .on_press_with(move |_: &mut App, act: &mut Act| act.open_url(url))
}

/// `short` where their Terminal finds `claude` by name, else `long`, as the service says.
fn typed(found: &Found, short: &'static str, long: &'static str) -> &'static str {
    match found.typed.as_deref() {
        Some("~/.local/bin/claude") => long,
        _ => short,
    }
}

/// The word to type in Terminal, with a button that copies it.
fn word(app: &App, k: &Tokens, word: &'static str) -> V {
    let copied = app.shell.claude_plan.copied == Some(word);
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            // A long line wraps beside its button.
            col().min_w(0.0).shrink(1.0).child(
                rich([code_span(k, word)])
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg),
            ),
        )
        .child(
            button(
                k,
                &format!(
                    "claude-plan-copy-{}",
                    word.trim_start_matches("~/.local/bin/").replace(' ', "-")
                ),
                if copied { "Copied" } else { "Copy" },
                Kind::Fill,
                true,
            )
            .on_press_with(move |app: &mut App, act: &mut Act| {
                act.copy(word.to_owned());
                app.shell.claude_plan.copied = Some(word);
            }),
        )
}

const TERMINAL: &str = "Open Terminal (it is in Applications, then Utilities), type this and \
     press Return:";

/// How a step stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stands {
    Done,
    /// The next one to do: the one that stands out.
    Now,
    Later,
}

/// One step: its number or a tick, what it is, and under it what is so.
fn step(k: &Tokens, number: usize, stands: Stands, what: &str, body: Vec<V>) -> V {
    let mark = col()
        .w(SPACE_5)
        .h(SPACE_5)
        .shrink(0.0)
        .radius(SPACE_5 / 2.0)
        .align(Align::Center)
        .justify(Justify::Center);
    let (mark, said) = match stands {
        Stands::Done => (
            mark.fill(k.tile_fill())
                .child(sign(Glyph::Check, SIZE_UI, k.fg)),
            "done",
        ),
        Stands::Now => (
            mark.fill(k.ink)
                .child(words(number.to_string(), SIZE_SMALL, LEADING_SMALL, k.on_ink).weight(600)),
            "to do now",
        ),
        Stands::Later => (
            mark.fill(k.tile_fill()).child(words(
                number.to_string(),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            )),
            "not yet",
        ),
    };
    let title =
        words(what, SIZE_UI, LEADING, k.fg).weight(if stands == Stands::Now { 600 } else { 500 });
    row()
        .key(format!("claude-plan-step-{number}"))
        .gap(SPACE_2)
        .child(mark.role(weft::Role::Image).label(said))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .gap(NAME_GAP)
                // On the middle of the mark beside it.
                .child(title.pad_edges(weft::Edges {
                    top: (SPACE_5 - LEADING) / 2.0,
                    ..Default::default()
                }))
                .child(col().gap(SPACE_2).children(body)),
        )
}

fn install_step(app: &App, k: &Tokens, found: &Found, stands: Stands) -> V {
    let version = found.version.as_deref();
    let body = if found.claude.is_none() {
        vec![
            paragraph(
                k,
                &format!(
                    "Claude Code is Anthropic's program that runs Claude on this Mac. Anthropic \
                     installs it with one line. {TERMINAL}"
                ),
            ),
            word(app, k, INSTALL_LINE),
            paragraph(k, "When it has finished, press Check again."),
            paragraph(
                k,
                "The Claude desktop app is not enough: it does not add the claude command that \
                 Bate runs.",
            ),
            wrap_row().child(opens(
                k,
                "claude-plan-get",
                "Open Anthropic's install page",
                Kind::Primary,
                INSTALL_PAGE,
            )),
        ]
    } else if found.too_old {
        let old = format!(
            "Update Claude Code: version {} is too old to be given Bate's tools privately. {TERMINAL}",
            version.unwrap_or("on this Mac")
        );
        vec![
            paragraph(k, &old),
            word(
                app,
                k,
                typed(found, "claude update", "~/.local/bin/claude update"),
            ),
            paragraph(k, "Then press Check again."),
            wrap_row().child(opens(
                k,
                "claude-plan-get",
                "Open Anthropic's install page",
                Kind::Ghost,
                INSTALL_PAGE,
            )),
        ]
    } else {
        let so = match version {
            Some(v) => format!("Claude Code {v} is on this Mac."),
            None => "Claude Code is on this Mac.".to_owned(),
        };
        vec![paragraph(k, &so)]
    };
    step(k, 1, stands, "Install Claude Code", body)
}

/// The program that connects Claude Code: installed, or what would be fetched and one button.
fn connect_step(app: &App, k: &Tokens, found: &Found, stands: Stands) -> V {
    const WHAT: &str = "Connect Bate to Claude Code";
    if stands == Stands::Done {
        let so = paragraph(k, "The connection to Claude Code is installed.");
        return step(k, 2, stands, WHAT, vec![so]);
    }
    let mut body = vec![paragraph(
        k,
        "Bate needs one small program, the connection to Claude Code. It is kept in Bate's own \
         folder.",
    )];
    if let Some(old) = found.adapter.as_ref().and_then(|a| a.old.as_deref()) {
        let version = if old.is_empty() {
            String::new()
        } else {
            format!(" (version {old})")
        };
        body.push(paragraph(
            k,
            &format!(
                "The one on this Mac{version} is too old: it would show your secrets to other \
                 programs. Bate installs its own and leaves yours as it is."
            ),
        ));
    }
    if stands == Stands::Now {
        body.push(paragraph(
            k,
            "To show what it would download, Bate reads its list of connections from the internet. \
             Nothing is installed until you press the button.",
        ));
        let saves = &app.state.pages.saves;
        let preview =
            (saves.output(PREVIEW)).and_then(|v| serde_json::from_value::<Preview>(v.clone()).ok());
        let mut why_not = None;
        if let Some(preview) = &preview {
            body.push(paragraph(
                k,
                &format!(
                    "Installing it downloads {} from {}. Each part is checked before it is used.",
                    size_text(preview.bytes),
                    preview.hosts.join(", ")
                ),
            ));
            if let Some(missing) = &preview.missing {
                body.push(forms::error(k, missing));
                body.push(paragraph(
                    k,
                    &format!(
                        "It runs on Node.js {} or newer, which Bate does not install. Install it, \
                         then press Check again.",
                        preview.node
                    ),
                ));
                body.push(wrap_row().child(opens(
                    k,
                    "claude-plan-node",
                    "Open the Node.js download page",
                    Kind::Fill,
                    NODE_PAGE,
                )));
                why_not = Some("Node.js is needed first.");
            }
        } else {
            why_not = Some("Looking at what it would download…");
        }
        if saves.busy(INSTALL) {
            why_not = Some("Installing. This can take a few minutes.");
        }
        let shown = preview.map(|p| p.version);
        body.push(
            wrap_row().child(
                button(
                    k,
                    "claude-plan-install",
                    "Install the connection",
                    Kind::Primary,
                    why_not.is_none(),
                )
                .on_press(move |app: &mut App| {
                    let fields = json!({"name": CONNECTION, "version": shown});
                    app.run(INSTALL, "install_agent", fields, &[]);
                }),
            ),
        );
        if let Some(why) = why_not {
            body.push(paragraph(k, why));
        }
        for why in [PREVIEW, INSTALL].iter().filter_map(|key| saves.error(key)) {
            body.push(forms::error(k, why));
        }
    } else if found.command.is_none() {
        body.push(paragraph(k, "You install it here after step 1."));
    }
    step(k, 2, stands, WHAT, body)
}

fn sign_in_step(app: &App, k: &Tokens, found: &Found, stands: Stands) -> V {
    const NEVER: &str = "Bate never does this for you and never sees your sign-in.";
    let body = if found.signed_in == Some(true) && installed(found) {
        vec![paragraph(k, "You are signed in to Claude Code.")]
    } else if !installed(found) {
        vec![paragraph(
            k,
            "After step 1 you sign in yourself, in Terminal, with your own Claude account.",
        )]
    } else {
        let lead = match found.signed_in {
            Some(false) => "You are not signed in yet.",
            _ => {
                "Bate cannot tell whether you are signed in, so your first message will show it. \
                  If you are not:"
            }
        };
        vec![
            paragraph(k, &format!("{lead} {TERMINAL}")),
            word(app, k, typed(found, "claude", "~/.local/bin/claude")),
            paragraph(
                k,
                &format!(
                    "Sign in there with your own Claude account, then press Check again. {NEVER}"
                ),
            ),
        ]
    };
    step(k, 3, stands, "Sign in to Claude, yourself", body)
}

/// Whether pressing "Allow the whole disk" changes the bot there and then: a bot already on
/// Claude Code has no button that would apply it later.
fn disk_step(
    app: &App,
    k: &Tokens,
    bot: Option<&Bot>,
    uses: bool,
    allowed: bool,
    stands: Stands,
) -> V {
    let mut body = Vec::new();
    if allowed {
        let waits = bot.is_some_and(|b| !b.whole_disk);
        body.push(paragraph(
            k,
            if waits {
                "Allowed. It takes effect when you press Use Claude Code."
            } else {
                "Allowed. Bate asks you only about what Claude Code asks Bate for."
            },
        ));
    } else {
        body.push(paragraph(
            k,
            "Claude Code and your sign-in are outside the bot's folder, so a bot on Claude Code can \
             reach your whole disk, without Bate's folder and network limits. Bate asks you only \
             about what Claude Code asks Bate for.",
        ));
        let id = bot.map(|b| b.id.clone());
        let now = if stands == Stands::Now {
            Kind::Primary
        } else {
            Kind::Fill
        };
        let free = !app.state.pages.saves.busy(DISK);
        body.push(wrap_row().child(
            button(k, "claude-plan-disk", "Allow the whole disk", now, free).on_press(
                move |app: &mut App| match id.clone() {
                    Some(bot) if uses => {
                        let fields = json!({"bot": bot, "wholeDisk": true});
                        app.state.pages.saves.clear(DISK);
                        app.run(DISK, "set_disk_access", fields, &[]);
                    }
                    allowed => app.shell.claude_plan.allowed = Some(allowed),
                },
            ),
        ));
        if let Some(why) = app.state.pages.saves.error(DISK) {
            body.push(forms::error(k, why));
        }
    }
    step(k, 4, stands, "Let the bot use your disk", body)
}

/// The steps to a bot on Claude Code, for `bot`, or for one that is made.
pub fn steps(app: &App, k: &Tokens, bot: Option<&Bot>) -> V {
    let mut out = col().key("claude-plan").gap(SPACE_3);
    let saves = &app.state.pages.saves;
    let page = &app.shell.claude_plan;
    let looking = saves.busy(CHECK);
    let again = button(
        k,
        "claude-plan-check",
        if looking { "Looking…" } else { "Check again" },
        Kind::Fill,
        !looking,
    )
    .on_press(look);
    let Some(found) = latest(app) else {
        return match saves.error(CHECK) {
            Some(why) => out
                .child(forms::error(k, why))
                .child(wrap_row().child(again)),
            None => out.child(paragraph(k, "Looking on this Mac…")),
        };
    };

    let uses = bot.is_some_and(|b| b.agent.as_deref().is_some_and(is_claude));
    let made = (page.made.as_ref()).and_then(|made| app.state.bots.iter().find(|b| &b.id == made));
    let target = bot.map(|b| b.id.clone());
    let allowed = bot.or(made).is_some_and(|b| b.whole_disk)
        || (!uses && page.allowed == Some(target.clone()));
    // What is done, and whether what is not done holds the setting up back. A sign-in that cannot
    // be told does not: the first message shows it.
    let done = [
        installed(&found),
        found.command.is_some(),
        installed(&found) && found.signed_in == Some(true),
        allowed,
    ];
    let holds = [!done[0], !done[1], found.signed_in == Some(false), !allowed];
    let next = holds.iter().position(|h| *h);
    let stands = |i: usize| match (done[i], next == Some(i)) {
        (true, _) => Stands::Done,
        (false, true) => Stands::Now,
        (false, false) => Stands::Later,
    };
    out = out
        .child(install_step(app, k, &found, stands(0)))
        .child(connect_step(app, k, &found, stands(1)))
        .child(sign_in_step(app, k, &found, stands(2)))
        .child(disk_step(app, k, bot, uses, allowed, stands(3)))
        .children(found.limits.iter().map(|limit| paragraph(k, &limit.text)))
        .child(paragraph(
            k,
            "Your own Claude Code settings, deny rules, hooks and key helpers do not apply in Bate.",
        ));
    if let Some(why) = saves.error(CHECK) {
        out = out.child(forms::error(k, why));
    }

    let mut buttons = vec![again];
    let mut why_not = None;
    if !uses {
        let words_of = match (&target, made, app.state.bots.is_empty()) {
            (Some(_), ..) => "Use Claude Code",
            (None, Some(_), _) => "Finish setting up your bot",
            (None, None, true) => "Make your first bot",
            (None, None, false) => "Make a bot",
        };
        why_not = match next {
            _ if page.step.is_some() => Some("Setting up…"),
            Some(0) if found.claude.is_some() => Some("To go on, update Claude Code (step 1)."),
            Some(0) => Some("To go on, install Claude Code (step 1)."),
            Some(1) => Some("To go on, install the connection (step 2)."),
            Some(2) => Some("To go on, sign in (step 3), then press Check again."),
            Some(_) => Some("To go on, allow the disk (step 4)."),
            None => None,
        };
        let kind = if next.is_none() {
            Kind::Primary
        } else {
            Kind::Fill
        };
        buttons.push(
            button(k, "claude-plan-start", words_of, kind, why_not.is_none())
                .on_press(move |app: &mut App| start(app, target.clone())),
        );
    }
    out = out.child(forms::actions(buttons));
    if let Some(why) = why_not {
        out = out.child(paragraph(k, why));
    }
    if let Some((of, why)) = &page.error
        && of.as_deref() == bot.map(|b| b.id.as_str())
    {
        out = out.child(forms::error(k, why));
    }
    out
}
