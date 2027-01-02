//! The Skills page of Add-ons: the skills of every bot in one list (what each is, who has it),
//! and one install for as many bots as chosen (`Skills.tsx`).

use crate::addons::{self, Flow, by_line, made_by, size_text, summary_text};
use crate::app::App;
use crate::catalog::{self, Action};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::sheet::{self, Content, Item, Step, Who};
use crate::skill_link::{self, Origin};
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Cx, El, MenuItem};

type V = El<App>;

/// Where the outcome of what a row does is kept.
const ACT: &str = "addons:skills:act";
/// Where `discover_skills` results are watched.
const DISCOVER: &str = "addons:skills:discover";
/// What a recording writes down and what it does not, said before one starts.
const RECORDED: &str = "Recorded: the pages you open in that browser tab (only the site and the path of their address), what you click, and which fields you type or choose in, by name. Up to 100 steps are kept.";
const NOT_RECORDED: &str = "Not recorded: what you type, which option you choose, your screen, your voice, other tabs and other apps. Text is kept only of buttons, links, tabs, menu commands and names of fields: at most 40 characters, and none with four digits in a row or a word over 24 characters.";

/// Form field keys for browser skill recording and review.
const RECORD_BOT: &str = "skills:record:bot";
const RECORD_URL: &str = "skills:record:url";
const REVIEW_MD: &str = "skills:review:markdown";
/// What the panel that picks a folder with a skill in it is asked for (`App::file_chosen`).
pub const FOLDER_PANEL: &str = "skills-folder";

#[derive(Debug, Default)]
pub struct Page {
    /// A preview that was asked for and has not come: the sheet opens when it does.
    looking: Option<Looking>,
    /// A `stop_recording` request in flight: the review sheet opens when it answers.
    pub(crate) stopping: Option<(String, String)>,
    /// Why the last preview or recording stop was refused.
    look_error: Option<String>,
    serial: u64,
    /// The bot whose Discard was pressed once: the next press throws the recording away.
    pub(crate) discarding: Option<String>,
    /// The sheet of "From a link…".
    pub(crate) link: crate::skill_link::Page,
}

impl Page {
    /// The page as it opens: a stop that is on its way is still waited for.
    pub(crate) fn fresh(&mut self) {
        *self = Page {
            stopping: self.stopping.take(),
            serial: self.serial,
            ..Page::default()
        };
    }
}

#[derive(Debug)]
struct Looking {
    key: String,
    source: Source,
    maker: String,
}

/// Where a skill is copied from: a folder, the same skill on a bot that has it, or an entry of
/// Bate's list (`sha256`: the archive that was shown).
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Path(String),
    FromBot { bot: String, name: String },
    Catalog { name: String, sha256: String },
}

/// A skill as one bot has it (`InstalledSkill`).
#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub author: Option<String>,
    pub enabled: bool,
    /// Where it is from, when it came from a link.
    pub source: Option<Origin>,
}

impl Skill {
    fn from_value(v: &Value) -> Option<Skill> {
        Some(Skill {
            name: v["name"].as_str()?.to_owned(),
            description: v["description"].as_str().unwrap_or_default().to_owned(),
            author: v["author"].as_str().map(str::to_owned),
            enabled: v["enabled"].as_bool().unwrap_or(false),
            source: Origin::from_value(&v["source"]),
        })
    }
}

/// What `preview_skill` says of a skill: the skill, and how much an install would copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub name: String,
    pub description: String,
    pub author: Option<String>,
    pub entries: u64,
    pub bytes: u64,
    /// What to look at in its files before it is installed.
    pub warnings: Vec<String>,
    /// `preview_skill_catalog` adds the entry of the list it came from.
    pub sha256: Option<String>,
    pub entry_author: Option<String>,
}

impl Preview {
    fn from_value(v: &Value) -> Option<Preview> {
        Some(Preview {
            name: v["skill"]["name"].as_str()?.to_owned(),
            description: v["skill"]["description"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            author: v["skill"]["author"].as_str().map(str::to_owned),
            entries: v["entries"].as_u64().unwrap_or(0),
            bytes: v["bytes"].as_u64().unwrap_or(0),
            warnings: skill_link::strings(&v["safetyWarnings"]),
            sha256: v["entry"]["sha256"].as_str().map(str::to_owned),
            entry_author: v["entry"]["author"].as_str().map(str::to_owned),
        })
    }
}

/// What opened the sheet.
#[derive(Debug, Clone)]
pub enum Ask {
    Install {
        preview: Box<Preview>,
        source: Source,
        maker: String,
    },
    /// "From a link…": what it shows is kept in [`Page::link`].
    Link,
    Remove {
        name: String,
    },
    Record {
        bot: String,
    },
    /// "Teach <bot> a task…" of a chat: the same recording, for the chat's bot.
    Teach {
        bot: String,
    },
    Review {
        bot: String,
        steps: u64,
        /// There were more steps than are kept.
        cut: bool,
    },
    /// "Make a skill from this chat" (`skill_draft`).
    Draft {
        bot: String,
    },
}

/// A local skill folder found on this Mac (`discover_skills`).
#[derive(Debug, Clone, PartialEq)]
pub struct Discovered {
    pub name: String,
    pub description: String,
    pub author: Option<String>,
    pub path: String,
    pub from: String,
}

impl Discovered {
    fn from_value(v: &Value) -> Option<Discovered> {
        Some(Discovered {
            name: v["name"].as_str()?.to_owned(),
            description: v["description"].as_str().unwrap_or_default().to_owned(),
            author: v["author"].as_str().map(str::to_owned),
            path: v["path"].as_str()?.to_owned(),
            from: v["from"].as_str().unwrap_or_default().to_owned(),
        })
    }
}

/// The page is shown: what it needs is asked for (`State::watch`, keys start `addons:list:`).
pub fn enter(app: &mut App) -> Vec<String> {
    addons::watch_lists(app, "skills", "list_skills", &["skills_changed"]);
    catalog::watch(app, "skills");
    app.state
        .watch(Resource::new(DISCOVER, "discover_skills", json!({}), &[]))
}

fn discovered(app: &App) -> Vec<Discovered> {
    app.state
        .pages
        .get(DISCOVER)
        .and_then(|v| v["skills"].as_array())
        .map(|items| items.iter().filter_map(Discovered::from_value).collect())
        .unwrap_or_default()
}

fn lists(app: &App) -> (Vec<(String, Vec<Skill>)>, addons::Lists) {
    let raw = addons::lists(app, "skills", "skills");
    let typed = raw
        .lists
        .iter()
        .map(|(bot, items)| {
            (
                bot.clone(),
                items.iter().filter_map(Skill::from_value).collect(),
            )
        })
        .collect();
    (typed, raw)
}

/// The bots that have the skill `name`.
fn has(app: &App, name: &str) -> Vec<String> {
    lists(app)
        .0
        .into_iter()
        .filter(|(_, items)| items.iter().any(|s| s.name == name))
        .map(|(bot, _)| bot)
        .collect()
}

/// Asks to look at a skill before it is installed; the sheet opens when the service has said.
fn look(app: &mut App, source: Source, maker: &str) {
    app.skills.serial += 1;
    let key = format!("addons:skills:look:{}", app.skills.serial);
    let (command, fields) = match &source {
        Source::Path(path) => ("preview_skill", json!({"path": path})),
        Source::FromBot { bot, name } => ("preview_skill", json!({"fromBot": bot, "name": name})),
        Source::Catalog { name, .. } => ("preview_skill_catalog", json!({"name": name})),
    };
    app.skills.look_error = None;
    app.skills.looking = Some(Looking {
        key: key.clone(),
        source,
        maker: maker.to_owned(),
    });
    app.read_now(&key, command, fields);
    // With no connection it is refused at once.
    opened(app);
}

/// The preview that is on its way is for nobody any more.
pub fn stop_looking(app: &mut App) {
    app.skills.looking = None;
}

/// The recording in `bot`'s browser ends; the sheet with what was recorded opens when the
/// service has said.
pub fn stop_recording(app: &mut App, bot: &str) {
    // The steps come once: a second stop would take the place of the first one's reply.
    if app.skills.stopping.is_some() {
        return;
    }
    if !app.connected() {
        app.state.error =
            Some("The recording was not stopped: Bate's service is not connected.".to_owned());
        return;
    }
    app.skills.discarding = None;
    app.skills.serial += 1;
    let key = format!("skills:stop:{}", app.skills.serial);
    app.skills.look_error = None;
    app.skills.stopping = Some((key.clone(), bot.to_owned()));
    app.read_now(&key, "stop_recording", json!({"bot": bot}));
}

/// "Teach <bot> a task…": the sheet that says what a recording writes down, and starts it.
pub fn teach(app: &mut App, bot: &str) {
    app.forms.set(RECORD_URL, "");
    sheet::open(
        app,
        sheet::Ask::Skill(Ask::Teach {
            bot: bot.to_owned(),
        }),
    );
}

/// A folder with a skill in it was chosen in the panel: it is looked at before anything is added.
pub fn chosen(app: &mut App, folder: &std::path::Path) {
    look(
        app,
        Source::Path(folder.to_string_lossy().into_owned()),
        made_by::FOLDER,
    );
}

/// A preview or stopped recording that was asked for has come, or was refused.
pub fn opened(app: &mut App) {
    skill_link::arrived(app);
    // A recording that ended another way takes the armed Discard with it.
    if let Some(bot) = &app.skills.discarding
        && !app.state.bots.iter().any(|b| &b.id == bot && b.recording)
    {
        app.skills.discarding = None;
    }
    if let Some((key, bot)) = app.skills.stopping.clone() {
        if let Some(value) = app.state.pages.get(&key).cloned() {
            app.skills.stopping = None;
            let steps = value["steps"].as_u64().unwrap_or(0);
            let markdown = value["markdown"].as_str().unwrap_or_default().to_owned();
            app.forms.set(REVIEW_MD, &markdown);
            let cut = value["cut"].as_bool() == Some(true);
            sheet::open(app, sheet::Ask::Skill(Ask::Review { bot, steps, cut }));
        } else if let Some(failure) = (app.state.pages.fetched(&key)).and_then(|f| f.error.as_ref())
        {
            let why = match failure.code.as_str() {
                crate::resource::LOST => {
                    "The connection was lost before the recorded steps came. If it still records, press Stop again or Discard."
                }
                _ => failure.message.as_str(),
            }
            .to_owned();
            // In a chat there is no page of skills to say it on.
            if app.screen == crate::app::Screen::Addons {
                app.skills.look_error = Some(why);
            } else {
                app.state.error = Some(why);
            }
            app.skills.stopping = None;
        }
    }
    let Some(looking) = &app.skills.looking else {
        return;
    };
    if let Some(value) = app.state.pages.get(&looking.key) {
        let preview = Preview::from_value(value);
        let Some(looking) = app.skills.looking.take() else {
            return;
        };
        let Some(preview) = preview else {
            return;
        };
        let source = match looking.source {
            Source::Catalog { name, .. } => Source::Catalog {
                name,
                sha256: preview.sha256.clone().unwrap_or_default(),
            },
            other => other,
        };
        sheet::open(
            app,
            sheet::Ask::Skill(Ask::Install {
                preview: Box::new(preview),
                source,
                maker: looking.maker,
            }),
        );
    } else if let Some(why) = app.state.pages.error(&looking.key) {
        app.skills.look_error = Some(why.to_owned());
        app.skills.looking = None;
    }
}

/// What the sheet of `ask` shows.
pub fn sheet(cx: &Cx, app: &App, k: &Tokens, ask: &Ask) -> Option<Content> {
    Some(match ask {
        Ask::Install {
            preview,
            source,
            maker,
        } => {
            let source = source.clone();
            // A copy of one that came from a link is from there too, and stays off if it is off.
            let copied = match &source {
                Source::FromBot { bot, name } => (lists(app).0.into_iter())
                    .find(|(b, _)| b == bot)
                    .and_then(|(_, skills)| skills.into_iter().find(|s| s.name == *name))
                    .and_then(|s| Some((s.source?, s.enabled))),
                _ => None,
            };
            let mut may = vec![
                "It does nothing by itself: the bot reads it when a task fits, and may use the files in it.".to_owned(),
                "Each command or file access the bot makes for it is asked about under that bot's permissions.".to_owned(),
            ];
            if let Some((_, false)) = copied {
                may.insert(
                    0,
                    "It stays switched off. Switch it on for a bot in the list of skills."
                        .to_owned(),
                );
            }
            Content {
                title: format!("Install {}", preview.name),
                about: Some(preview.description.clone()),
                maker: Some(maker.clone()),
                author: preview
                    .author
                    .clone()
                    .or_else(|| preview.entry_author.clone()),
                facts: vec![
                    format!(
                        "{} {}, {}",
                        preview.entries,
                        if preview.entries == 1 {
                            "file or folder"
                        } else {
                            "files and folders"
                        },
                        size_text(preview.bytes)
                    ),
                    "Instructions in SKILL.md, and the files they refer to.".to_owned(),
                ],
                may,
                agree: None,
                fields: match &copied {
                    Some((from, _)) => skill_link::whence(k, from, &preview.warnings),
                    None => skill_link::cautions(
                        k,
                        "skill-warnings",
                        "Read these parts first",
                        &preview.warnings,
                    )
                    .map(|said| (SPACE_3, SPACE_3, said))
                    .into_iter()
                    .collect(),
                },
                who: Some(Who {
                    legend: "Install for",
                    items: bots_for(app, &preview.name),
                    ticked: Vec::new(),
                    optional: false,
                }),
                action: "Install".to_owned(),
                danger: false,
                status: None,
                blocked: None,
                ready: true,
                steps: Box::new(move |ids, _| {
                    ids.iter()
                        .map(|bot| {
                            let (command, mut fields) = match &source {
                                Source::Catalog { name, sha256 } => (
                                    "install_skill_catalog",
                                    json!({"name": name, "sha256": sha256}),
                                ),
                                Source::Path(path) => ("install_skill", json!({"path": path})),
                                Source::FromBot { bot, name } => {
                                    ("install_skill", json!({"fromBot": bot, "name": name}))
                                }
                            };
                            fields["bot"] = json!(bot);
                            Step {
                                who: bot.clone(),
                                what: None,
                                command,
                                fields,
                                then: vec![addons::list_key("skills", bot)],
                            }
                        })
                        .collect()
                }),
            }
        }
        Ask::Link => skill_link::content(app, cx, k, |name| bots_for(app, name)),
        Ask::Remove { name } => {
            let having = has(app, name);
            let name = name.clone();
            Content {
                title: format!("Remove {name}"),
                about: Some(format!(
                    "This deletes the folder skills/{name} and everything in it from each bot ticked, including files the bot added there. The folder it was installed from is not touched."
                )),
                maker: None,
                author: None,
                facts: Vec::new(),
                may: Vec::new(),
                agree: None,
                fields: Vec::new(),
                who: Some(Who {
                    legend: "Remove from",
                    items: app
                        .state
                        .bots
                        .iter()
                        .filter(|b| having.contains(&b.id))
                        .map(|b| Item {
                            id: b.id.clone(),
                            bot: Some(b.clone()),
                            label: b.name.clone(),
                            note: None,
                            off: false,
                        })
                        .collect(),
                    ticked: having,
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
                            what: None,
                            command: "delete_skill",
                            fields: json!({"bot": bot, "name": name}),
                            then: vec![addons::list_key("skills", bot)],
                        })
                        .collect()
                }),
            }
        }
        Ask::Record { bot } => {
            let about = format!(
                "Perform the workflow in the bot's Chrome window, then press Stop recording to review the drafted SKILL.md. {RECORDED} {NOT_RECORDED}"
            );
            let mut sheet = recording(app, cx, k, bot);
            sheet.title = "Teach a bot a task".to_owned();
            sheet.about = Some(about);
            let bots: Vec<(&str, &str)> = (app.state.bots.iter())
                .map(|b| (b.id.as_str(), b.name.as_str()))
                .collect();
            let choice = forms::select(
                app,
                cx,
                RECORD_BOT,
                "Bot browser",
                &bots,
                bot,
                |app: &mut App, id| {
                    if let Some(open) = &mut app.addons.sheet {
                        open.ask = sheet::Ask::Skill(Ask::Record { bot: id.to_owned() });
                    }
                },
            );
            let choice = weft::col()
                .gap(SPACE_1)
                .child(crate::controls::words(
                    "Bot browser",
                    SIZE_SMALL,
                    LEADING,
                    k.fg_muted,
                ))
                .child(choice);
            sheet.fields.insert(0, (SPACE_3, SPACE_3, choice));
            sheet
        }
        Ask::Teach { bot } => {
            let name = app
                .state
                .bots
                .iter()
                .find(|b| b.id == *bot)
                .map_or_else(|| "the bot".to_owned(), |b| b.name.clone());
            let about = format!(
                "Do the task yourself in {name}'s browser, then press Stop in the chat. You check what was written down before anything is saved."
            );
            let mut sheet = recording(app, cx, k, bot);
            sheet.title = format!("Teach {name} a task");
            sheet.about = Some(about);
            let says = |words: &str| crate::controls::words(words, SIZE_UI, LEADING, k.fg);
            sheet.fields.insert(0, (SPACE_2, 0.0, says(RECORDED)));
            sheet.fields.insert(1, (SPACE_2, 0.0, says(NOT_RECORDED)));
            sheet
        }
        Ask::Draft { bot } => crate::skill_draft::sheet(app, cx, k, bot),
        Ask::Review { bot, steps, cut } => {
            let markdown = app.forms.value(REVIEW_MD, "").to_owned();
            let field = weft::col()
                .gap(SPACE_1)
                .child(crate::controls::words(
                    "SKILL.md", SIZE_SMALL, LEADING, k.fg_muted,
                ))
                .child(forms::area(app, k, REVIEW_MD, "SKILL.md", "", 12).build(cx));
            let ready = !markdown.trim().is_empty();
            let left_out = if *cut {
                format!(" Only the first {steps} steps were kept.")
            } else {
                String::new()
            };
            Content {
                title: "Review recorded skill".to_owned(),
                about: Some(format!(
                    "Captured {steps} {}.{left_out} Nothing you typed was kept. Write no password here; the bot asks for it or uses a saved secret.",
                    if *steps == 1 { "step" } else { "steps" }
                )),
                maker: None,
                author: None,
                facts: Vec::new(),
                may: Vec::new(),
                agree: None,
                fields: vec![(SPACE_3, SPACE_3, field)],
                who: Some(Who {
                    legend: "Save for",
                    items: bots(app),
                    ticked: vec![bot.clone()],
                    optional: false,
                }),
                action: "Save skill".to_owned(),
                danger: false,
                status: None,
                blocked: None,
                ready,
                steps: Box::new(move |ids, _| {
                    ids.iter()
                        .map(|bot| Step {
                            who: bot.clone(),
                            what: None,
                            command: "save_recorded_skill",
                            fields: json!({"bot": bot, "markdown": markdown}),
                            then: vec![addons::list_key("skills", bot)],
                        })
                        .collect()
                }),
            }
        }
    })
}

/// Every bot, as a sheet lists whom something is for.
pub(crate) fn bots(app: &App) -> Vec<Item> {
    app.state
        .bots
        .iter()
        .map(|b| Item {
            id: b.id.clone(),
            bot: Some(b.clone()),
            label: b.name.clone(),
            note: None,
            off: false,
        })
        .collect()
}

/// Every bot, as the sheet that installs the skill `name` lists them.
fn bots_for(app: &App, name: &str) -> Vec<Item> {
    let having = has(app, name);
    let mut items = bots(app);
    for item in items.iter_mut().filter(|i| having.contains(&i.id)) {
        item.note = Some("Has it already: this replaces it".to_owned());
    }
    items
}

/// The sheet that starts a recording in `bot`'s browser, without its title and words.
fn recording(app: &App, cx: &Cx, k: &Tokens, bot: &str) -> Content {
    let url = app.forms.value(RECORD_URL, "").trim().to_owned();
    let bot = bot.to_owned();
    let field = weft::col()
        .gap(SPACE_1)
        .child(crate::controls::words(
            "Starting address (optional)",
            SIZE_SMALL,
            LEADING,
            k.fg_muted,
        ))
        .child(
            forms::field(app, k, RECORD_URL, "Starting address (optional)", "")
                .placeholder("https://example.com")
                .build(cx),
        );
    Content {
        title: String::new(),
        about: None,
        maker: None,
        author: None,
        facts: Vec::new(),
        may: Vec::new(),
        agree: None,
        fields: vec![(SPACE_3, SPACE_3, field)],
        who: None,
        action: "Start recording".to_owned(),
        danger: false,
        status: None,
        blocked: None,
        ready: true,
        steps: Box::new(move |_, _| {
            let mut fields = json!({"bot": bot});
            if !url.is_empty() {
                fields["url"] = json!(url);
            }
            vec![Step {
                who: bot.clone(),
                what: None,
                command: "start_recording",
                fields,
                then: Vec::new(),
            }]
        }),
    }
}

fn switch_to(bot: &str, name: &str, enabled: bool) -> impl Fn(&mut App) + 'static {
    let (bot, name) = (bot.to_owned(), name.to_owned());
    move |app: &mut App| {
        app.run(
            ACT,
            "set_skill_enabled",
            json!({"bot": bot, "name": name, "enabled": enabled}),
            &[&addons::list_key("skills", &bot)],
        )
    }
}

pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let (typed, raw) = lists(app);
    let bots = app.state.bots.len();
    let rows_of = addons::placed(&typed, |s| s.name.clone(), |s| s.name.clone());
    let mut flow = Flow::new();
    let mut head_buttons = Vec::new();
    if let Some(recording_bot) = app.state.bots.iter().find(|b| b.recording) {
        let bot_id = recording_bot.id.clone();
        let label = format!("Stop recording ({})", recording_bot.name);
        head_buttons.push(
            forms::action(k, "skills-stop-record", &label, Kind::Primary, true, true).on_press(
                move |app: &mut App| {
                    stop_recording(app, &bot_id);
                },
            ),
        );
    } else if let Some(first) = app.state.bots.first() {
        let bot_id = first.id.clone();
        head_buttons.push(
            forms::action(k, "skills-record", "Teach a task…", Kind::Fill, true, true).on_press(
                move |app: &mut App| {
                    app.forms.set(RECORD_URL, "");
                    sheet::open(
                        app,
                        sheet::Ask::Skill(Ask::Record {
                            bot: bot_id.clone(),
                        }),
                    );
                },
            ),
        );
    }
    head_buttons.push(
        forms::action(k, "skills-choose", "Choose folder…", Kind::Fill, true, true).on_press_with(
            |_: &mut App, act| {
                act.open_panel(
                    FOLDER_PANEL,
                    weft::OpenOptions::new()
                        .directories(true)
                        .title("Choose folder"),
                );
            },
        ),
    );
    head_buttons.push(
        forms::action(k, "skills-link", "From a link…", Kind::Fill, true, true)
            .on_press(skill_link::open),
    );
    addons::head(&mut flow, k, "Installed", head_buttons);
    if rows_of.is_empty() {
        flow.p(addons::note(
            k,
            if raw.loading {
                "Loading…"
            } else {
                "No skills yet. Choose a folder with a SKILL.md in it, or paste a link."
            },
        ));
    }
    let mut tiles = Vec::new();
    for r in &rows_of {
        let (first_bot, first) = &r.users[0];
        let mut lines = vec![addons::small(k, &first.description)];
        if let Some(author) = &first.author {
            lines.push(addons::small(k, &by_line(author)));
        }
        for line in skill_link::origins(app, &r.users) {
            lines.push(addons::small(k, &line));
        }
        let (bot, name) = (first_bot.clone(), r.name.clone());
        let remove_name = r.name.clone();
        let buttons = vec![addons::row_menu(
            app,
            cx,
            k,
            &format!("skill-{}", r.name),
            &r.name,
            vec![
                MenuItem::new("Add to bots…").on_press(move |app: &mut App| {
                    let from = addons::bot_name(app, &bot);
                    look(
                        app,
                        Source::FromBot {
                            bot: bot.clone(),
                            name: name.clone(),
                        },
                        &made_by::copy(&from),
                    )
                }),
                MenuItem::new("Remove…").on_press(move |app: &mut App| {
                    sheet::open(
                        app,
                        sheet::Ask::Skill(Ask::Remove {
                            name: remove_name.clone(),
                        }),
                    )
                }),
            ],
        )];
        let on: Vec<String> = (r.users.iter())
            .filter(|(_, s)| s.enabled)
            .map(|(b, _)| addons::bot_name(app, b))
            .collect();
        let on: Vec<&str> = on.iter().map(String::as_str).collect();
        let inside = addons::details(
            app,
            k,
            &format!("addons:skills:open:{}", r.name),
            &addons::on_for(&on, bots),
            vec![summary_text(k, &addons::on_for(&on, bots))],
            || {
                vec![addons::inner_rows(
                    r.users
                        .iter()
                        .map(|(bot, s)| {
                            addons::inner_line(vec![
                                addons::bot_switch(
                                    k,
                                    format!("skill-{}-{bot}-on", r.name),
                                    &addons::bot_name(app, bot),
                                    s.enabled,
                                    true,
                                    switch_to(bot, &r.name, !s.enabled),
                                ),
                                addons::inline(
                                    k,
                                    if s.enabled {
                                        "On"
                                    } else {
                                        "Off: the bot is not told of it"
                                    },
                                ),
                            ])
                        })
                        .collect(),
                )]
            },
        );
        tiles.push(addons::tile(
            k,
            format!("skill-{}", r.name),
            addons::tile_line(addons::what(k, &r.name, lines), buttons),
            vec![inside],
        ));
    }
    flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
    let found = discovered(app);
    if !found.is_empty() {
        addons::head(&mut flow, k, "On this Mac", Vec::new());
        let mut local_tiles = Vec::new();
        for d in found {
            let mut lines = vec![addons::small(k, &d.description)];
            if let Some(author) = &d.author {
                lines.push(addons::small(k, &by_line(author)));
            }
            if !d.from.is_empty() {
                lines.push(addons::small(k, &d.from));
            }
            let path = d.path.clone();
            // Two folders may hold skills of one name.
            let key = format!("discovered-skill-{}", d.path);
            let btn = forms::action(
                k,
                format!("install-discovered-{}", d.path),
                "Install…",
                Kind::Fill,
                true,
                true,
            )
            .on_press(move |app: &mut App| look(app, Source::Path(path.clone()), made_by::FOUND));
            local_tiles.push(addons::tile(
                k,
                key,
                addons::tile_line(addons::what(k, &d.name, lines), vec![btn]),
                Vec::new(),
            ));
        }
        flow.push(SPACE_2, SPACE_2, addons::rows(local_tiles));
    }
    catalog::add(
        cx,
        &mut flow,
        app,
        k,
        ("skills", Some("No skills are listed yet.")),
        |e| {
            vec![addons::small(
                k,
                &size_text(e["size"].as_u64().unwrap_or(0)),
            )]
        },
        |e| {
            let name = e["name"].as_str().unwrap_or_default().to_owned();
            Some(Action {
                label: "Install…".to_owned(),
                run: Box::new(move |app: &mut App| {
                    look(
                        app,
                        Source::Catalog {
                            name: name.clone(),
                            sha256: String::new(),
                        },
                        made_by::SKILL_LIST,
                    )
                }),
            })
        },
    );
    let failed = app
        .state
        .pages
        .saves
        .error(ACT)
        .map(str::to_owned)
        .or_else(|| app.skills.look_error.clone())
        .or_else(|| catalog::failure(app, "skills"))
        .or(raw.error);
    if let Some(why) = failed {
        flow.p(addons::error_line(k, &why).key("addons-error"));
    }
    flow.col()
}
