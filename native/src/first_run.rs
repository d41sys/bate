//! The first run (`FirstRun.tsx`, `firstRun.ts`, `useNeedsProvider`): with no way to reach a model
//! yet (neither ChatGPT nor a model server) the middle of the window is one card with four
//! choices of the same weight: ChatGPT, Claude Code on the person's own plan, a Claude API key and
//! another model server. Once one is set
//! up the first bot is made when there is none and opens with a first message in its box. Where the
//! window has no bot open and no first run, the page says what to do; in a chat with no model a
//! line over the box leads back to the card.

use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::resource::Resource;
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use weft::{Act, Align, Cx, El, Justify, Role, TextAlign, col, row, text};

type V = El<App>;

/// What the service says of ChatGPT (`get_chatgpt`).
const CHATGPT: &str = "shell:chatgpt";
/// And of the model server (`get_provider`).
pub(crate) const PROVIDER: &str = "shell:provider";

/// The keys of the changes the card makes.
const SIGN_IN: &str = "shell:first:sign-in";
const SERVER: &str = "shell:first:server";
const CREATE: &str = "shell:first:create";
const SET_BOT: &str = "shell:first:set-bot";

/// The card's fields: what is typed is kept under these keys, like any form's.
const URL: &str = "first-url";
const MODEL: &str = "first-model";
const API_KEY: &str = "first-key";
/// The folds of the two choices that have fields; one is open at a time.
const FOLD: &str = "first-server";
const CLAUDE_FOLD: &str = "first-claude";
const PLAN_FOLD: &str = "first-claude-plan";
/// What the control of "set this up" says where there is no model.
const SET_UP: &str = "Set up a model";

/// What a bot is made from: the form's start, and the bot signing in makes.
#[derive(Debug, Clone, Copy)]
pub struct Starter {
    pub name: &'static str,
    pub purpose: &'static str,
    pub avatar: &'static str,
}

/// The first bot, made when the person signs in, and the message the box starts with.
pub const FIRST_BOT: Starter = Starter {
    name: "Scout",
    purpose: "Answers questions and works on the files in its folder.",
    avatar: "compass",
};

/// What the box of the first bot starts with.
pub const FIRST_MESSAGE: &str = "Say hello, then tell me three things you can do for me here.";

/// What the service says of the model server (`get_provider`).
#[derive(Debug, Deserialize)]
struct Provider {
    url: Option<String>,
}

/// What the service says of ChatGPT (`get_chatgpt`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatGpt {
    pub signed_in: bool,
    /// A registration is saved: another account can be asked for.
    #[serde(default)]
    pub registered: bool,
    /// The address of the sign-in that waits for the browser.
    #[serde(default)]
    pub signing_in: Option<String>,
    /// That sign-in uses the saved registration, which OpenAI may refuse on its own page.
    #[serde(default)]
    pub reusing: bool,
}

/// Starts a sign-in for another ChatGPT account, by a button that says `words`; the run is
/// kept under `run`.
pub(crate) fn another_account(
    k: &Tokens,
    key: impl Into<String>,
    words: &str,
    run: &'static str,
) -> V {
    forms::action(k, key, words, Kind::Ghost, true, true)
        .label("Use another account")
        .on_press(move |app: &mut App| {
            crate::claude_key::end(app);
            app.shell.first_run.error = None;
            app.sign_in(run, "sign_in_chatgpt", json!({"another": true}));
        })
}

/// What a window shows while a ChatGPT sign-in waits for the browser, which was sent to `url`;
/// with a `title`, the line that it waits is said small, under it. `reusing`: the saved
/// registration is used, so the person is told what to do if OpenAI's page refuses it.
pub(crate) fn chatgpt_waiting(
    k: &Tokens,
    title: Option<&str>,
    prefix: &str,
    run: &'static str,
    url: &str,
    reusing: bool,
) -> V {
    let url = url.to_owned();
    let line = "Waiting for your browser…";
    let said = match title {
        Some(title) => forms::named(
            words(title, SIZE_UI, LEADING, k.fg).weight(500),
            vec![words(line, SIZE_SMALL, LEADING_SMALL, k.fg_muted).role(Role::Status)],
        ),
        None => col().child(words(line, SIZE_UI, LEADING, k.fg).role(Role::Status)),
    };
    let said = said.children(reusing.then(|| {
        words(
            "If the page shows an error, cancel and sign in again.",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        )
    }));
    col().gap(PART_GAP).child(said).child(forms::actions(vec![
        forms::action(
            k,
            format!("{prefix}-reopen"),
            "Open again",
            Kind::Fill,
            true,
            true,
        )
        .label("Open the page again")
        .on_press_with(move |_: &mut App, act: &mut Act| act.open_url(url.clone())),
        another_account(k, format!("{prefix}-another"), "Another account", run),
        forms::action(
            k,
            format!("{prefix}-cancel"),
            "Cancel",
            Kind::Ghost,
            true,
            true,
        )
        .on_press(move |app: &mut App| {
            app.run(run, "cancel_chatgpt_sign_in", json!({}), &[]);
        }),
    ]))
}

/// Whether no provider is set yet: neither ChatGPT nor a model server. `fromEnv` does not count:
/// the service sets it whenever no server is saved, with or without an address in its environment
/// (that address is `url`).
pub fn needs_provider(chatgpt: bool, url: Option<&str>) -> bool {
    !chatgpt && url.is_none()
}

/// Where the first bot's making has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Create,
    Set(String),
}

/// What the window keeps of the first run.
#[derive(Debug, Default)]
pub struct Page {
    /// "Set up later" was pressed (the page keeps it, to not show the card at every start).
    later: bool,
    /// A chat's "Set up a model" asked for the card.
    asked: bool,
    /// Where it is kept; nowhere, and it is not kept.
    home: Option<PathBuf>,
    /// What was last known of whether a model was needed.
    was_needed: Option<bool>,
    /// The card is taller than its window, and there is more of it below.
    more_below: bool,
    step: Option<Step>,
    error: Option<String>,
}

impl Page {
    /// Keeps "Set up later" in `home` and reads it from there.
    pub fn keep_in(&mut self, home: PathBuf) {
        self.later = later_file(&home).exists();
        self.home = Some(home);
    }
}

fn later_file(home: &std::path::Path) -> PathBuf {
    home.join("first-run-later")
}

/// The window asks for what it needs to know: whether a model can be reached.
pub fn start(app: &mut App) {
    app.watch(Resource::new(
        CHATGPT,
        "get_chatgpt",
        json!({}),
        &["chatgpt_changed"],
    ));
    app.watch(Resource::new(PROVIDER, "get_provider", json!({}), &[]));
}

/// Whether neither ChatGPT nor a model server is set; none until the service has said (and for
/// good when it refuses the sign-in's state, as it does another device).
fn no_provider(app: &App) -> Option<bool> {
    let chatgpt = app.state.pages.value::<ChatGpt>(CHATGPT)?;
    let provider = app.state.pages.value::<Provider>(PROVIDER)?;
    Some(needs_provider(chatgpt.signed_in, provider.url.as_deref()))
}

/// Whether the first run is still to be done: no bot has anything to answer with, neither a
/// provider nor an installed agent of its own. None until the service has said, the bots included.
pub fn needed(app: &App) -> Option<bool> {
    if !no_provider(app)? {
        return Some(false);
    }
    if app.state.bots.iter().any(runs_agent) {
        return Some(false);
    }
    (app.state.listed || !app.state.bots.is_empty()).then_some(true)
}

pub(crate) fn runs_agent(bot: &Bot) -> bool {
    bot.agent.as_ref().is_some_and(|a| !a.is_empty())
}

/// The first card is up on Today: the first run is to be done and "Set up later" was not pressed.
pub(crate) fn showing(app: &App) -> bool {
    needed(app) == Some(true) && !app.shell.first_run.later
}

/// The card is up where no bot is open: also when a chat's "Set up a model" asked for it, though
/// another bot can answer.
fn card_up(app: &App) -> bool {
    showing(app) || (app.shell.first_run.asked && no_provider(app) == Some(true))
}

/// A bot that has no model to answer with: the chat says so, with a sign-in. An installed agent
/// chooses its own model.
pub fn signs_in(app: &App, bot: &Bot) -> bool {
    no_provider(app) == Some(true) && !runs_agent(bot)
}

/// A frame the service sends: a sign-in that failed in the browser says why on the card, and
/// any other news of the sign-in takes that away.
pub fn observe(app: &mut App, line: &str) {
    if !line.contains("chatgpt_changed") {
        return;
    }
    let Ok(frame) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if frame["type"] != "chatgpt_changed" {
        return;
    }
    let why = frame["error"].as_str().map(str::to_owned);
    if why.is_none() {
        app.state.pages.saves.clear(SIGN_IN);
    }
    app.shell.first_run.error = why;
}

/// After the lines that came: the first bot is made when the person has signed in, and the next
/// step of making it is taken when the one before has gone.
pub fn after_lines(app: &mut App) {
    let now = no_provider(app);
    let page = &mut app.shell.first_run;
    let signed_in = page.was_needed == Some(true) && now == Some(false);
    if now.is_some() {
        page.was_needed = now;
    }
    if signed_in && app.state.bots.is_empty() && page.step.is_none() {
        page.step = Some(Step::Create);
        app.state.pages.saves.clear(CREATE);
        app.run(CREATE, "create_bot", json!({"name": FIRST_BOT.name}), &[]);
    }
    advance(app);
}

/// A failure while making the bot is said, and the making stops.
fn stop(app: &mut App, why: String) {
    let page = &mut app.shell.first_run;
    page.step = None;
    page.error = Some(why);
}

/// What the service answered to the step `key`, or what went wrong with it: none while it is on
/// its way.
fn outcome(app: &mut App, key: &str) -> Option<Result<Value, String>> {
    let saves = &app.state.pages.saves;
    if saves.busy(key) {
        return None;
    }
    if let Some(why) = saves.error(key) {
        return Some(Err(why.to_owned()));
    }
    saves.output(key).cloned().map(Ok)
}

fn advance(app: &mut App) {
    let Some(step) = app.shell.first_run.step.clone() else {
        return;
    };
    let key = match &step {
        Step::Create => CREATE,
        Step::Set(_) => SET_BOT,
    };
    let Some(done) = outcome(app, key) else {
        return;
    };
    let done = match done {
        Ok(done) => done,
        Err(why) => return stop(app, why),
    };
    match step {
        Step::Create => {
            let Some(bot) = done["bot"]["id"].as_str().map(str::to_owned) else {
                return stop(app, "the service did not say which bot it made".to_owned());
            };
            app.shell.first_run.step = Some(Step::Set(bot.clone()));
            app.run(
                SET_BOT,
                "set_bot",
                json!({"bot": bot, "instructions": FIRST_BOT.purpose, "avatar": FIRST_BOT.avatar}),
                &[],
            );
        }
        Step::Set(bot) => finish(app, &bot),
    }
}

/// The first bot is open, and its box starts with the first message.
fn finish(app: &mut App, bot: &str) {
    app.shell.first_run.step = None;
    app.shell.first_run.error = None;
    app.open(bot);
    app.state.compose = Some(FIRST_MESSAGE.to_owned());
}

/// The card again, after "Set up later": the card is shown, and the bot in front is let go.
pub fn sign_in_again(app: &mut App) {
    let page = &mut app.shell.first_run;
    page.later = false;
    page.asked = true;
    if let Some(home) = &page.home {
        let _ = std::fs::remove_file(later_file(home));
    }
    app.close_bot();
}

fn later(app: &mut App) {
    crate::claude_key::end(app);
    let page = &mut app.shell.first_run;
    page.later = true;
    page.asked = false;
    if let Some(home) = &page.home
        && std::fs::create_dir_all(home).is_ok()
    {
        let _ = std::fs::write(later_file(home), "");
    }
}

/// Why the card's last change did not go: a sign-in that failed, the server that was refused, or
/// the first bot that could not be made.
pub fn failed(app: &App) -> Option<&str> {
    app.shell
        .first_run
        .error
        .as_deref()
        .or_else(|| app.state.pages.saves.error(SIGN_IN))
        .or_else(|| app.state.pages.saves.error(SERVER))
}

fn open_server(app: &mut App) {
    let typed = |key| app.forms.typed(key).unwrap_or_default().trim().to_owned();
    let (url, model, key) = (typed(URL), typed(MODEL), typed(API_KEY));
    crate::claude_key::end(app);
    app.shell.first_run.error = None;
    app.run(
        SERVER,
        "set_provider",
        json!({"url": url, "key": key, "model": model}),
        &[PROVIDER, CHATGPT],
    );
}

// ---- The view ----

/// What is in the middle of the window when no bot is open: the card of the first run, or what to
/// do next.
pub fn body(cx: &Cx, app: &App, k: &Tokens) -> V {
    let page = &app.shell.first_run;
    let mut centre = col()
        .key("empty")
        .grow(1.0)
        .align(Align::Center)
        .pad(SPACE_5)
        .gap(SPACE_3);
    if card_up(app) {
        // The line under the scroller is as tall as the padding it stands in for.
        centre = centre.pad_edges(weft::Edges {
            top: SPACE_4,
            right: SPACE_4,
            bottom: 0.0,
            left: SPACE_4,
        });
        // The spaces above and below keep the card in the middle, and close up when the window
        // is lower than the card, which then scrolls from its top.
        let scroller = centre
            .min_h(0.0)
            .scroll_y()
            .gap(0.0)
            .on_scroll(|app: &mut App, at| app.shell.first_run.more_below = !at.at_end)
            .child(col().grow(1.0))
            .child(card(cx, app, k))
            .child(col().grow(1.0));
        // The line has its place whether it is said or not: were it added only when there is
        // more, it could make the view too low for a card that fits without it.
        let mut below = row()
            .h(SPACE_4)
            .shrink(0.0)
            .justify(Justify::Center)
            .gap(SPACE_1);
        if page.more_below {
            below = below
                .key("first-run-more")
                .child(sign(Glyph::ChevronDown, ICON, k.fg_muted))
                .child(words(
                    "Scroll for more",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                ));
        }
        return col().grow(1.0).min_h(0.0).child(scroller).child(below);
    }
    centre = centre.justify(Justify::Center);
    // Signed in: the card is gone, but a failure while making the bot is still said.
    if let Some(why) = &page.error {
        centre = centre.child(
            col()
                .key("first-run-error")
                .role(Role::Alert)
                .label(why)
                .pad_xy(SPACE_4, SPACE_3)
                .radius(RADIUS_M)
                .fill(k.warn_soft)
                .shrink(0.0)
                .cursor(weft::Cursor::Pointer)
                .on_press(|app: &mut App| app.shell.first_run.error = None)
                .child(words(why, SIZE_UI, LEADING, k.warn)),
        );
    }
    let said = if !app.state.bots.is_empty() || !app.state.projects.is_empty() {
        "Choose a bot or a project."
    } else {
        "Make a bot with +, or start a project, to begin."
    };
    centre = centre.child(
        words(said, SIZE_UI, LEADING, k.fg_muted)
            .role(Role::Text)
            .shrink(0.0),
    );
    centre.children(sign_in_offer(app, k))
}

/// After "Set up later", the way back to it: on the empty chat and on Today.
pub(crate) fn sign_in_offer(app: &App, k: &Tokens) -> Option<V> {
    (needed(app) == Some(true) && app.shell.first_run.later).then(|| {
        forms::action(k, "first-run-sign-in", SET_UP, Kind::Fill, false, true)
            .on_press(sign_in_again)
    })
}

/// How large Bate's mark stands over the welcome.
const WELCOME_MARK: f32 = 64.0;

/// What a choice of the card says of itself: its name, one line, and the sign at its end.
fn choice_head(k: &Tokens, head: V, title: &str, hint: &str, mark: Glyph) -> V {
    head.gap(SPACE_2)
        .pad_xy(SPACE_4, SPACE_3)
        .hover_fill(k.bg_soft_2)
        .child(
            forms::named(
                words(title, SIZE_UI, LEADING, k.fg).weight(500),
                vec![words(hint, SIZE_SMALL, LEADING_SMALL, k.fg_muted)],
            )
            .w(0.0)
            .grow(1.0),
        )
        .child(sign(mark, ICON, k.fg_muted).shrink(0.0))
}

/// The tile of a choice.
fn tile(k: &Tokens, content: V) -> V {
    col().radius(RADIUS_L).fill(k.bg_card).child(content)
}

/// A choice with fields: its tile opens under its name, and closes the other.
fn fold(
    app: &App,
    k: &Tokens,
    key: &'static str,
    title: &str,
    hint: &str,
    fields: impl FnOnce() -> V,
) -> V {
    let open = app.forms.is_open(key);
    let head = controls::button(k, key.to_owned(), title, false);
    let mark = if open {
        Glyph::ChevronDown
    } else {
        Glyph::ChevronRight
    };
    tile(
        k,
        controls::fold(
            key,
            choice_head(k, head, title, hint, mark),
            open,
            move |app: &mut App, to| {
                app.forms.set_open(FOLD, false);
                app.forms.set_open(CLAUDE_FOLD, false);
                app.forms.set_open(PLAN_FOLD, false);
                app.forms.set_open(key, to);
                if key == PLAN_FOLD && to {
                    crate::claude_plan::look(app);
                }
            },
            || {
                fields().pad_edges(weft::Edges {
                    top: SPACE_1,
                    right: SPACE_4,
                    bottom: SPACE_4,
                    left: SPACE_4,
                })
            },
        ),
    )
}

/// The fields of another model server.
fn server_fields(cx: &Cx, app: &App, k: &Tokens) -> V {
    let typed = |key| app.forms.typed(key).unwrap_or_default().trim().is_empty();
    let ready = !typed(URL) && !typed(MODEL);
    let labelled = |label: &str, field: V| {
        col()
            .gap(SPACE_1)
            .child(words(label, SIZE_UI, LEADING, k.fg))
            .child(field)
    };
    col()
        .gap(SPACE_3)
        .child(labelled(
            "URL",
            forms::field(app, k, URL, "URL", "")
                .placeholder("http://127.0.0.1:1234/v1")
                .build(cx),
        ))
        .child(labelled(
            "Model",
            forms::field(app, k, MODEL, "Model", "")
                .placeholder("the model's name")
                .build(cx),
        ))
        .child(labelled(
            "API key",
            forms::field(app, k, API_KEY, "API key", "")
                .placeholder("optional")
                .masked(true)
                .build(cx),
        ))
        .child(use_button(app, k, ready))
}

/// `.first-run`: one card with the three ways to a model.
fn card(cx: &Cx, app: &App, k: &Tokens) -> V {
    let chatgpt = controls::button(
        k,
        "first-run-chatgpt".to_owned(),
        "Sign in with ChatGPT",
        false,
    )
    .on_press(|app: &mut App| {
        crate::claude_key::end(app);
        app.shell.first_run.error = None;
        app.sign_in(SIGN_IN, "sign_in_chatgpt", json!({}));
    });
    let sign = app.state.pages.value::<ChatGpt>(CHATGPT);
    let chatgpt = match sign.as_ref().and_then(|c| c.signing_in.as_deref()) {
        Some(url) => tile(
            k,
            chatgpt_waiting(
                k,
                Some("Sign in with ChatGPT"),
                "first-run",
                SIGN_IN,
                url,
                sign.as_ref().is_some_and(|c| c.reusing),
            )
            .pad(SPACE_4),
        ),
        None => {
            let choice = tile(
                k,
                choice_head(
                    k,
                    chatgpt.radius(RADIUS_L),
                    "Sign in with ChatGPT",
                    "Your plan. Opens the browser.",
                    Glyph::External,
                ),
            );
            if sign.is_some_and(|c| c.registered) {
                // In the tile, its words under the tile's words.
                let another =
                    another_account(k, "first-run-another", "Use another account", SIGN_IN);
                choice.child(
                    row()
                        .pad_edges(weft::Edges {
                            top: 0.0,
                            right: SPACE_2,
                            bottom: SPACE_2,
                            left: SPACE_2,
                        })
                        .child(another),
                )
            } else {
                choice
            }
        }
    };
    // With bots already there, none is made.
    let lead = if app.state.bots.is_empty() {
        "Choose how your bots reach a model. Bate then makes your first bot to talk to."
    } else {
        "Choose how your bots reach a model."
    };
    let mut card = col()
        .key("first-run")
        .role(Role::Group)
        .label("First run")
        .w_full()
        .max_w(THREAD_W * 0.6)
        .shrink(0.0)
        .pad(SPACE_5)
        .gap(SPACE_3)
        .child(
            row()
                .justify(Justify::Center)
                .child(crate::icons::mark(WELCOME_MARK)),
        )
        .child(
            text("Welcome to Bate")
                .role(Role::Heading)
                .font_size(SIZE_DISPLAY)
                .letter_spacing(SIZE_DISPLAY * TRACKING_HEAD)
                .line_height(LEADING_DISPLAY)
                .weight(WEIGHT_STRONG)
                .text_align(TextAlign::Center)
                .color(k.fg),
        )
        .child(
            text(lead)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .text_align(TextAlign::Center)
                .color(k.fg_muted),
        )
        .child({
            let mut choices = col().gap(SPACE_2).child(chatgpt);
            // With a bot on Claude Code already, the card would only make a second one; another
            // bot is put on it under its Settings.
            let claude = |b: &Bot| {
                b.agent
                    .as_deref()
                    .is_some_and(crate::claude_plan::is_claude)
            };
            if app.state.bots.iter().any(claude) {
                choices = choices.child(
                    text(
                        "This bot can use Claude Code too: choose it in the bot's Settings, \
                         under Engine.",
                    )
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg_muted),
                );
            } else {
                choices = choices.child(fold(
                    app,
                    k,
                    PLAN_FOLD,
                    crate::claude_plan::CHOICE,
                    "The Claude Code you have, on your subscription.",
                    || crate::claude_plan::steps(app, k, None),
                ));
            }
            choices
                .child(fold(
                    app,
                    k,
                    CLAUDE_FOLD,
                    "Claude API key",
                    "Claude models, billed by Anthropic.",
                    || crate::claude_key::form(cx, app, k),
                ))
                .child(fold(
                    app,
                    k,
                    FOLD,
                    "Another model server",
                    "A local or hosted server, by its address.",
                    || server_fields(cx, app, k),
                ))
        })
        .child(
            forms::action(
                k,
                "first-run-later",
                "Set up later",
                Kind::Ghost,
                false,
                true,
            )
            .on_press(later),
        );
    if let Some(why) = failed(app) {
        card = card.child(
            words(why, SIZE_UI, LEADING, k.danger)
                .role(Role::Alert)
                .text_align(TextAlign::Center),
        );
    }
    card
}

/// "Use this server": a primary button of a form, which says no until it can be sent.
fn use_button(app: &App, k: &Tokens, ready: bool) -> V {
    if app.state.pages.saves.busy(SERVER) {
        return controls::busy(k, "first-run-server", "Use this server", false);
    }
    controls::action(
        k,
        "first-run-server",
        "Use this server",
        Kind::Primary,
        false,
        ready,
    )
    .on_press(open_server)
}

/// The line over the box of a chat with no model: `{bot} has no model to answer with yet.` and the
/// way to set one up (`.banner` with a button).
pub fn chat_banner(app: &App, k: &Tokens, bot: &Bot) -> Option<V> {
    if !signs_in(app, bot) {
        return None;
    }
    Some(
        controls::banner(
            k,
            &format!("{} has no model to answer with yet.", bot.name),
            false,
        )
        .key("sign-in-notice")
        .role(Role::Status)
        .label(SET_UP)
        .shrink(0.0)
        .child(
            controls::action(k, "sign-in", SET_UP, Kind::Fill, false, true).on_press(sign_in_again),
        ),
    )
}

/// Where the first run is the screen: no bot open, no project, and the card is up. For the sheet,
/// which shows `body` then.
pub fn is_screen(app: &App) -> bool {
    match app.screen {
        Screen::Chat => card_up(app),
        Screen::Today => showing(app),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_run_lasts_until_chatgpt_or_a_model_server_is_set() {
        assert!(needs_provider(false, None));
        assert!(!needs_provider(true, None));
        assert!(!needs_provider(false, Some("http://127.0.0.1:1234/v1")));
        // A key alone names no server, and neither does the environment with no address in it.
        assert!(needs_provider(false, None));
    }

    #[test]
    fn the_first_bot_fits_what_the_service_accepts() {
        let bot = FIRST_BOT;
        assert!((1..=80).contains(&bot.name.chars().count()));
        assert!((1..=8000).contains(&bot.purpose.chars().count()));
        assert!(crate::avatars::has(bot.avatar), "an icon of the set");
        assert!(bot.avatar.chars().count() <= 8);
        // The purpose is the first line of the instructions.
        assert!(!bot.purpose.contains('\n'));
    }
}
