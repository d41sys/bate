//! "From a link…": the sheet that looks at a link to GitHub, lets the person choose when there is
//! more than one skill, and shows every file of the one it would install.
//!
//! The sheet is [`crate::sheet`]'s. Its action first looks at the link; once a skill is shown it
//! installs that one, and the service refuses it when a file is another one by then.

use crate::addons::{self, Flow, size_text};
use crate::app::App;
use crate::controls::{self, mono, words};
use crate::forms::{self, Kind};
use crate::reveal::mark_plain;
use crate::sheet::{self, Content, Item, Step, Who};
use crate::tokens::*;
use crate::{routines, skills, workplaces};
use serde_json::{Value, json};
use weft::{Act, Align, Cx, El, col, list, row, wrap_row};

type V = El<App>;

const LINK: &str = "skills:link";
/// What the looks at a link are asked and answered under.
const LOOK: &str = "skills:link:look:";
/// What is open of the files that are shown.
const FILES: &str = "skills:link:file:";
/// The top of what the sheet asks.
const TOP: &str = "skill-link-top";
/// How high the text of one file may be before it scrolls.
const TEXT_MAX_H: f32 = 320.0;
/// A longer line is shown in parts.
const LINE_MAX: usize = 1000;

/// Where a skill is from (`source` of `list_skills`).
#[derive(Debug, Clone, PartialEq)]
pub struct Origin {
    pub repository: String,
    /// Empty: the whole repository.
    pub folder: String,
    pub commit: String,
    /// The commit may be from someone else's copy of the repository.
    pub unverified: bool,
}

impl Origin {
    pub fn from_value(v: &Value) -> Option<Origin> {
        Some(Origin {
            repository: v["repository"].as_str()?.to_owned(),
            folder: v["folder"].as_str()?.to_owned(),
            commit: v["commit"].as_str()?.to_owned(),
            unverified: v["unverified"].as_bool().unwrap_or(false),
        })
    }

    /// In one line, as the list of skills says it.
    pub fn line(&self) -> String {
        let commit = self.commit.get(..7).unwrap_or(&self.commit);
        let folder = if self.folder.is_empty() {
            String::new()
        } else {
            format!(", folder {}", mark_plain(&self.folder))
        };
        let whose = if self.unverified {
            ", not confirmed to be theirs"
        } else {
            ""
        };
        format!(
            "From github.com/{}{folder}, commit {commit}{whose}",
            self.repository
        )
    }

    fn fields(&self) -> Value {
        json!({"repository": self.repository, "folder": self.folder, "commit": self.commit})
    }
}

/// Where the copies of one skill are from, a line for each place. When the bots' copies are not
/// all from there, it says whose is.
pub fn origins(app: &App, users: &[(String, skills::Skill)]) -> Vec<String> {
    let mut places: Vec<(&Origin, Vec<String>)> = Vec::new();
    for (bot, skill) in users {
        let Some(origin) = &skill.source else {
            continue;
        };
        let name = addons::bot_name(app, bot);
        match places.iter_mut().find(|(o, _)| *o == origin) {
            Some((_, bots)) => bots.push(name),
            None => places.push((origin, vec![name])),
        }
    }
    (places.iter())
        .map(|(origin, bots)| {
            if bots.len() == users.len() {
                origin.line()
            } else {
                format!("{}: {}", bots.join(", "), origin.line())
            }
        })
        .collect()
}

/// What the sheet knows of the link so far.
#[derive(Debug, Default)]
pub struct Page {
    /// The look that is on its way: its key, and the folder that was chosen if one was.
    looking: Option<(String, Option<String>)>,
    choices: Option<Choices>,
    shown: Option<Shown>,
}

#[derive(Debug)]
struct Choices {
    source: Origin,
    folders: Vec<String>,
    more: bool,
}

#[derive(Debug)]
struct Shown {
    source: Origin,
    name: String,
    description: String,
    author: Option<String>,
    entries: u64,
    bytes: u64,
    sha256: String,
    warnings: Vec<String>,
    files: Vec<File>,
}

#[derive(Debug)]
struct File {
    path: String,
    size: u64,
    runnable: bool,
    /// Its lines, hidden characters marked; none when it is not text.
    lines: Option<Vec<String>>,
}

pub(crate) fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

/// The lines of `text` as they are drawn: a tab as spaces, what hides marked.
fn lines_of(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = line.replace('\t', "    ");
        let line = if line.bytes().all(|b| (b' '..=b'~').contains(&b)) {
            line
        } else {
            mark_plain(&line)
        };
        let mut rest = line.as_str();
        while rest.len() > LINE_MAX {
            let (part, after) = rest.split_at(rest.floor_char_boundary(LINE_MAX));
            lines.push(part.to_owned());
            rest = after;
        }
        lines.push(rest.to_owned());
    }
    lines
}

impl Shown {
    fn from_value(v: &Value) -> Option<Shown> {
        Some(Shown {
            source: Origin::from_value(&v["source"])?,
            name: v["skill"]["name"].as_str()?.to_owned(),
            description: v["skill"]["description"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            author: v["skill"]["author"].as_str().map(str::to_owned),
            entries: v["entries"].as_u64().unwrap_or(0),
            bytes: v["bytes"].as_u64().unwrap_or(0),
            sha256: v["sha256"].as_str()?.to_owned(),
            warnings: strings(&v["safetyWarnings"]),
            files: v["files"]
                .as_array()?
                .iter()
                .filter_map(|f| {
                    Some(File {
                        path: mark_plain(f["path"].as_str()?),
                        size: f["size"].as_u64().unwrap_or(0),
                        runnable: f["runnable"].as_bool().unwrap_or(false),
                        lines: f["text"].as_str().map(lines_of),
                    })
                })
                .collect(),
        })
    }
}

/// The sheet opens with an empty box for the link.
pub fn open(app: &mut App) {
    app.skills.link = Page::default();
    app.forms.set(LINK, "");
    sheet::open(app, sheet::Ask::Skill(skills::Ask::Link));
}

/// The sheet is closed: what it knew goes, and an answer still on its way is for no other sheet.
pub fn forget(app: &mut App) {
    app.skills.link = Page::default();
    app.state.pages.unwatch(LOOK);
}

/// The sheet's action while no skill is shown: the link is looked at. False when the action is
/// not that, but the install.
pub fn go(app: &mut App) -> bool {
    let is_link = app
        .addons
        .sheet
        .as_ref()
        .is_some_and(|o| matches!(o.ask, sheet::Ask::Skill(skills::Ask::Link)));
    if !is_link || app.skills.link.shown.is_some() {
        return false;
    }
    let link = app.forms.value(LINK, "").trim().to_owned();
    if !link.is_empty() && app.skills.link.looking.is_none() {
        app.skills.link.choices = None;
        look(app, None, json!({"link": link}));
    }
    true
}

fn look(app: &mut App, chosen: Option<String>, fields: Value) {
    if let Some(open) = &mut app.addons.sheet {
        open.error.clear();
    }
    app.addons.serial += 1;
    let key = format!("{LOOK}{}", app.addons.serial);
    app.skills.link.looking = Some((key.clone(), chosen));
    app.read_now(&key, "preview_skill_link", fields);
    // With no connection it is refused at once.
    arrived(app);
}

fn choose(app: &mut App, folder: &str) {
    if app.skills.link.looking.is_some() {
        return;
    }
    let Some(choices) = &app.skills.link.choices else {
        return;
    };
    let source = Origin {
        folder: folder.to_owned(),
        ..choices.source.clone()
    };
    look(app, Some(folder.to_owned()), source.fields());
}

/// What was asked of the link has come, or was refused.
pub fn arrived(app: &mut App) {
    let Some((key, _)) = app.skills.link.looking.clone() else {
        return;
    };
    let pages = &app.state.pages;
    let why = if let Some(value) = pages.get(&key) {
        if let Some(shown) = Shown::from_value(value) {
            app.forms.forget_prefix(FILES);
            app.forms.set_open(&format!("{FILES}0"), true);
            app.skills.link.shown = Some(shown);
            None
        } else if let Some(source) = Origin::from_value(&value["source"]) {
            app.skills.link.choices = Some(Choices {
                source,
                folders: (value["choices"].as_array().into_iter().flatten())
                    .filter_map(|c| c["folder"].as_str().map(str::to_owned))
                    .collect(),
                more: value["more"].as_bool().unwrap_or(false),
            });
            None
        } else {
            Some("The answer could not be read.".to_owned())
        }
    } else if let Some(why) = pages.error(&key).filter(|_| !pages.lost(&key)) {
        Some(why.to_owned())
    } else if !pages.awaits(&key) {
        Some("The connection to the service was lost.".to_owned())
    } else {
        return;
    };
    app.skills.link.looking = None;
    app.state.pages.unwatch(&key);
    if let (Some(why), Some(open)) = (why, &mut app.addons.sheet) {
        open.error = why;
    }
}

/// What the sheet shows. `bots` are those it can be installed for.
pub fn content(app: &App, cx: &Cx, k: &Tokens, bots: impl Fn(&str) -> Vec<Item>) -> Content {
    let page = &app.skills.link;
    let Some(shown) = &page.shown else {
        return asking(app, cx, k);
    };
    let (source, sha256) = (shown.source.fields(), shown.sha256.clone());
    let mut fields = Vec::new();
    if page.choices.is_some() {
        let back = forms::action(
            k,
            "skill-link-back",
            "Choose another skill",
            Kind::Fill,
            true,
            true,
        )
        .on_press_with(|app: &mut App, act| {
            act.scroll_into_view(TOP);
            app.skills.link.shown = None;
            if let Some(open) = &mut app.addons.sheet {
                open.error.clear();
            }
        });
        fields.push((SPACE_2, SPACE_2, row().child(back)));
    }
    fields.extend(whence(k, &shown.source, &shown.warnings));
    fields.push((SPACE_3, SPACE_3, files(app, k, &shown.files)));
    Content {
        title: format!("Install {}", shown.name),
        about: Some(mark_plain(&shown.description)),
        maker: Some(if shown.source.unverified {
            "Someone on GitHub. Bate cannot tell who, and has not checked what the skill says."
                .to_owned()
        } else {
            format!(
                "Whoever may change {} on GitHub. Bate has not checked what the skill says.",
                shown.source.repository
            )
        }),
        author: shown.author.clone(),
        facts: vec![format!(
            "{} {}, {}",
            shown.entries,
            if shown.entries == 1 {
                "file or folder"
            } else {
                "files and folders"
            },
            size_text(shown.bytes)
        )],
        may: vec![
            "It starts switched off. Switch it on for a bot in the list of skills.".to_owned(),
            "Once on, the bot reads it when a task fits, and may use the files in it.".to_owned(),
            "Each command or file access the bot makes for it is asked about under that bot's permissions.".to_owned(),
        ],
        who: Some(Who {
            legend: "Install for",
            items: bots(&shown.name),
            ticked: Vec::new(),
            optional: false,
        }),
        action: "Install".to_owned(),
        fields,
        steps: Box::new(move |ids, _| {
            ids.iter()
                .map(|bot| {
                    let mut fields = source.clone();
                    fields["bot"] = json!(bot);
                    fields["sha256"] = json!(sha256);
                    Step {
                        who: bot.clone(),
                        command: "install_skill_link",
                        fields,
                        then: vec![addons::list_key("skills", bot)],
                        what: None,
                    }
                })
                .collect()
        }),
        agree: None,
        danger: false,
        status: None,
        blocked: None,
        ready: true,
    }
}

/// The box for the link, and under it the skills to choose from.
fn asking(app: &App, cx: &Cx, k: &Tokens) -> Content {
    let page = &app.skills.link;
    let link = forms::field(app, k, LINK, "Link", "")
        .placeholder("https://github.com/owner/repository")
        .on_submit(|app: &mut App, _: &mut Act| sheet::go(app))
        .build(cx);
    let about = "Paste the link of a public GitHub repository, or of a folder in one. You see every file before anything is installed.";
    let mut fields = vec![
        (
            SPACE_2,
            SPACE_2,
            words(about, SIZE_UI, LEADING, k.fg).key(TOP),
        ),
        (SPACE_3, SPACE_3, routines::labelled(k, "Link", link)),
    ];
    if let Some(choices) = &page.choices {
        fields.push((SPACE_3, SPACE_3, choosing(k, page, choices)));
    }
    Content {
        title: "Install a skill from a link".to_owned(),
        about: None,
        maker: None,
        author: None,
        facts: Vec::new(),
        may: Vec::new(),
        agree: None,
        fields,
        who: None,
        action: "Look".to_owned(),
        danger: false,
        ready: page.looking.is_none() && !app.forms.value(LINK, "").trim().is_empty(),
        // With skills to choose from it is said over them, where it is in sight.
        status: (page.looking.is_some() && page.choices.is_none())
            .then(|| "Looking at the link…".to_owned()),
        blocked: None,
        steps: Box::new(|_, _| Vec::new()),
    }
}

fn choosing(k: &Tokens, page: &Page, choices: &Choices) -> V {
    let count = choices.folders.len();
    let chosen = page.looking.as_ref().and_then(|(_, c)| c.as_deref());
    let says = if chosen.is_some() {
        "Downloading the files of this skill…".to_owned()
    } else if choices.more {
        format!("The first {count} skills here. For another one, paste the link of its folder.")
    } else {
        format!("{count} skills here. Choose one.")
    };
    // The sides are for the ring of a focused row, which the scrolling body would cut.
    let mut rows = col().gap(SPACE_1).pad_xy(SPACE_0, 0.0);
    for (i, folder) in choices.folders.iter().enumerate() {
        let (name, place) = match folder.rsplit_once('/') {
            Some((_, name)) => (mark_plain(name), mark_plain(folder)),
            None if folder.is_empty() => (
                choices.source.repository.clone(),
                "The whole repository".to_owned(),
            ),
            None => (mark_plain(folder), mark_plain(folder)),
        };
        let at = folder.clone();
        let busy = page.looking.is_some();
        let line = controls::button(k, format!("skill-link-choice-{i}"), &name, busy)
            .w_full()
            .min_h(ROW_H)
            .pad_xy(SPACE_2, SPACE_2)
            .child(
                forms::named(
                    words(&name, SIZE_UI, LEADING, k.fg),
                    vec![words(&place, SIZE_SMALL, LEADING_SMALL, k.fg_muted)],
                )
                .w(0.0)
                .grow(1.0),
            );
        let line = controls::filled(line, (chosen == Some(folder)).then_some(k.bg_current));
        rows = rows.child(if busy {
            line
        } else {
            line.hover_fill(k.bg_hover)
                .on_press_with(move |app: &mut App, act| {
                    act.scroll_into_view(TOP);
                    choose(app, &at);
                })
        });
    }
    col()
        .gap(SPACE_2)
        .child(words(says, SIZE_UI, LEADING, k.fg))
        .child(rows)
}

/// Where a skill is from, and what to know of it before it is installed.
pub fn whence(k: &Tokens, source: &Origin, said: &[String]) -> Vec<(f32, f32, V)> {
    let mut fields = vec![(SPACE_3, SPACE_3, from(k, source))];
    if source.unverified || !said.is_empty() {
        fields.push((SPACE_3, SPACE_3, warnings(k, source, said)));
    }
    fields
}

fn from(k: &Tokens, source: &Origin) -> V {
    let mut lines = vec![workplaces::code_line(
        k,
        "Repository",
        &format!("github.com/{}", source.repository),
    )];
    if !source.folder.is_empty() {
        lines.push(workplaces::code_line(
            k,
            "Folder",
            &mark_plain(&source.folder),
        ));
    }
    lines.push(workplaces::code_line(k, "Commit", &source.commit));
    col()
        .gap(SPACE_1)
        .child(sheet::h3(k, "Where it is from"))
        .child(col().gap(SPACE_0).children(lines))
}

fn warnings(k: &Tokens, source: &Origin, said: &[String]) -> V {
    let whose = source.unverified.then(|| {
        let repository = &source.repository;
        caution(
            k,
            "It may be someone else's",
            &[format!(
                "Bate did not find this commit in the main branch of {repository}. It may come from someone else's copy of it, so the name says nothing about who wrote it."
            )],
        )
    });
    let said = (!said.is_empty()).then(|| caution(k, "Read these parts first", said));
    cautious(k, "skill-link-warnings")
        .children(whose)
        .children(said)
}

/// The box of what the service `said` to look at in a thing before it is installed or shared, if
/// it said anything.
pub(crate) fn cautions(k: &Tokens, key: &str, title: &str, said: &[String]) -> Option<V> {
    (!said.is_empty()).then(|| cautious(k, key).child(caution(k, title, said)))
}

fn cautious(k: &Tokens, key: &str) -> V {
    col()
        .key(key.to_owned())
        .gap(PART_GAP)
        .pad(SPACE_3)
        .radius(RADIUS_M)
        .fill(k.warn_soft)
}

fn caution(k: &Tokens, title: &str, said: &[String]) -> V {
    let line = |s: &String| words(mark_plain(s), SIZE_SMALL, LEADING_SMALL, k.fg);
    col()
        .gap(SPACE_1)
        .child(words(title, SIZE_UI, LEADING, k.warn).weight(WEIGHT_STRONG))
        .children(said.iter().map(line))
}

fn files(app: &App, k: &Tokens, files: &[File]) -> V {
    let mut flow = Flow::new();
    flow.push(
        0.0,
        SPACE_2,
        sheet::h3(k, &addons::counted(files.len(), "file", "files")),
    );
    for (i, file) in files.iter().enumerate() {
        let mut summary = vec![
            mono(&file.path, SIZE_SMALL, LEADING, k.fg),
            addons::summary_text(k, &size_text(file.size)),
        ];
        if file.runnable {
            summary.push(addons::summary_text(k, "Can be run"));
        }
        if file.lines.is_none() {
            summary.push(addons::summary_text(k, "Not text, cannot be shown"));
        }
        flow.push(
            SPACE_2,
            SPACE_2,
            addons::details(
                app,
                k,
                &format!("{FILES}{i}"),
                &file.path,
                vec![
                    wrap_row()
                        .gap(SPACE_2)
                        .align(Align::Center)
                        .children(summary),
                ],
                || inside(k, i, file),
            ),
        );
    }
    flow.col()
}

/// The text of a file under its line.
fn inside(k: &Tokens, i: usize, file: &File) -> Vec<V> {
    let Some(lines) = &file.lines else {
        return vec![under(addons::note(
            k,
            "This file is not text, so it cannot be shown.",
        ))];
    };
    if lines.is_empty() {
        return vec![under(addons::note(k, "This file is empty."))];
    }
    let ink = k.fg;
    let text = list(
        format!("skill-link-lines-{i}"),
        lines.len(),
        |n| format!("line-{n}"),
        move |app: &App, _: &Cx, n| {
            let line = (app.skills.link.shown.as_ref())
                .and_then(|s| s.files.get(i)?.lines.as_ref()?.get(n))
                .map_or("", String::as_str);
            // An empty line keeps its height.
            mono(
                if line.is_empty() { " " } else { line },
                SIZE_SMALL,
                LEADING_SMALL,
                ink,
            )
            .selectable()
        },
    )
    .estimate(|_| LEADING_SMALL);
    vec![under(
        col().radius(RADIUS_M).fill(k.tile_fill()).child(
            col()
                .key(format!("skill-link-text-{i}"))
                .scroll_y()
                .max_h(TEXT_MAX_H)
                .pad(SPACE_3)
                .child(text),
        ),
    )]
}

fn under(what: V) -> V {
    col()
        .pad_edges(weft::Edges {
            top: SPACE_2,
            ..Default::default()
        })
        .child(what)
}
