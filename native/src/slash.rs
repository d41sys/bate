//! What a `/` at the start of a message calls up: the commands of the chat, the prompts the person
//! saved and the skills of its bot, in a list over the message box. The focus stays in the box, whose arrows, Enter, Tab and
//! Esc choose a line; what is typed on narrows the list. With no line left there is no list, and
//! the words are a message like any other (`/usr/bin` is one from its second `/` on).

use crate::app::{App, BOX, COMPOSER, Popover};
use crate::controls::{self, Moves};
use crate::icons::{Glyph, sign};
use crate::nav::Do;
use crate::resource::Resource;
use crate::settings_prompts;
use crate::talk;
use crate::tokens::*;
use crate::view::{self, over_box};
use proto::prompts::SavedPrompt;
use serde_json::json;
use weft::{Act, Align, Cursor, El, Justify, KeyEvent, Role, col};

type V = El<App>;

/// The list over the box.
pub const LIST: &str = "slash-list";
/// What the bot's skills are kept under while its chat is open.
const SKILLS: &str = "slash:skills";
/// What the saved prompts are kept under while a chat is open.
const PROMPTS: &str = "slash:prompts";
/// The words of the commands: no saved prompt may have one of them for its name.
pub const WORDS: [&str; 15] = [
    "new",
    "temp",
    "compact",
    "plan",
    "aside",
    "model",
    "find",
    "changes",
    "attach",
    "picture",
    "recording",
    "meeting",
    "teach",
    "stop",
    "skill",
];
/// The most lines seen at once: the half of one says that there are more under it.
const SEEN: f32 = 8.5;
/// How much sooner a line's quiet words are cut than what it does: so much that not a letter of
/// that goes while there are quiet words left.
const GIVES_WAY: f32 = 1e6;

/// The key of the line of the command `word`.
pub fn line_key(word: &str) -> String {
    format!("slash-{word}")
}

/// The key of the line of the skill `name`, which may be named as a command is.
pub fn skill_key(name: &str) -> String {
    format!("slash-skill-{name}")
}

/// The key of the line of the saved prompt `name`.
pub fn prompt_key(name: &str) -> String {
    format!("slash-prompt-{name}")
}

#[derive(Default)]
pub struct Page {
    /// The person typed since the list was put away. A draft that begins with a `/` calls up none.
    open: bool,
    /// The line the keys and the pointer are on.
    at: usize,
    pointer: Moves,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
    New,
    Temporary,
    Compact,
    Model,
    Plan,
    Aside,
    Find,
    Changes,
    Attach,
    Picture,
    Recording,
    Meeting,
    Teach,
    MakeSkill,
    Stop,
    /// The text of the saved prompt goes into the box.
    Prompt,
    /// The message goes on with the skill named.
    Skill,
}

impl Run {
    /// The group its line is in.
    fn group(self) -> &'static str {
        match self {
            Run::Prompt => "Saved prompts",
            Run::Skill => "Skills",
            _ => "Commands",
        }
    }
}

struct Line {
    /// What is typed after the `/`: a command's word, or a skill's name.
    word: String,
    label: String,
    /// Quiet words at the line's end.
    hint: String,
    /// It cannot be done now; `hint` says why.
    off: bool,
    /// It is on already.
    on: bool,
    run: Run,
}

impl Line {
    fn key(&self) -> String {
        match self.run {
            Run::Prompt => prompt_key(&self.word),
            Run::Skill => skill_key(&self.word),
            _ => line_key(&self.word),
        }
    }
}

/// What is typed after the `/` that `text` begins with, while it is one word that names no path.
fn typed(text: &str) -> Option<&str> {
    let word = text.strip_prefix('/')?;
    (!word.contains(|c: char| c == '/' || c.is_whitespace())).then_some(word)
}

/// `word` begins with what was typed, or one of the words of `label` does.
fn found(typed: &str, word: &str, label: &str) -> bool {
    let typed = typed.to_lowercase();
    word.starts_with(&typed)
        || label
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(&typed))
}

/// Every command the open chat has.
fn commands(app: &App) -> Vec<Line> {
    let Some(bot) = app.bot() else {
        return Vec::new();
    };
    let own = bot.agent.as_ref().is_none_or(Vec::is_empty);
    let mut all = Vec::new();
    let mut add = |word: &str, label: String, off: Option<&str>, run| {
        debug_assert!(WORDS.contains(&word), "{word}");
        all.push(Line {
            word: word.to_owned(),
            label,
            hint: off.map_or_else(|| format!("/{word}"), str::to_owned),
            off: off.is_some(),
            on: run == Run::Plan && app.plan_mode,
            run,
        });
    };
    add("new", "New conversation".into(), None, Run::New);
    add(
        "temp",
        "New temporary conversation".into(),
        None,
        Run::Temporary,
    );
    if own {
        let busy = (!app.free()).then_some("after this reply");
        add(
            "compact",
            "Compact this conversation".into(),
            busy,
            Run::Compact,
        );
        add("plan", "Plan first, change nothing".into(), None, Run::Plan);
        add(
            "aside",
            "Ask aside…".into(),
            talk::aside_refused(app),
            Run::Aside,
        );
    }
    if !crate::first_run::signs_in(app, bot) {
        add("model", "Choose a model…".into(), None, Run::Model);
    }
    add("find", "Find in chat".into(), None, Run::Find);
    add("changes", "Show changes".into(), None, Run::Changes);
    add("attach", "Attach files…".into(), None, Run::Attach);
    add(
        "picture",
        "Attach a picture of a window…".into(),
        None,
        Run::Picture,
    );
    add(
        "recording",
        "Notes from a recording…".into(),
        None,
        Run::Recording,
    );
    add(
        "meeting",
        "Record a meeting…".into(),
        crate::meeting::refused(app),
        Run::Meeting,
    );
    add(
        "teach",
        format!("Teach {} a task…", bot.name),
        view::teach_refused(app, bot),
        Run::Teach,
    );
    if own {
        add(
            "skill",
            "Make a skill from this chat…".into(),
            talk::aside_refused(app),
            Run::MakeSkill,
        );
    }
    // The last: a `/` and a stray Enter must not stop it.
    if app.working() {
        add("stop", format!("Stop {}", bot.name), None, Run::Stop);
    }
    all
}

/// The prompts the person saved.
fn prompts(app: &App) -> Vec<Line> {
    let line = |p: SavedPrompt| Line {
        hint: settings_prompts::gist(&p.text).to_owned(),
        label: p.name.clone(),
        word: p.name,
        off: false,
        on: false,
        run: Run::Prompt,
    };
    let kept = settings_prompts::read(app.state.pages.get(PROMPTS));
    kept.into_iter().map(line).collect()
}

/// The skills of the open bot that are on.
fn skills(app: &App) -> Vec<Line> {
    app.state
        .pages
        .get(SKILLS)
        .and_then(|v| v["skills"].as_array())
        .into_iter()
        .flatten()
        .filter(|s| s["enabled"] == true)
        .filter_map(|s| {
            let name = s["name"].as_str()?;
            Some(Line {
                word: name.to_owned(),
                label: name.to_owned(),
                hint: s["description"].as_str().unwrap_or_default().to_owned(),
                off: false,
                on: false,
                run: Run::Skill,
            })
        })
        .collect()
}

/// The lines for what is typed, the commands first, and in each group those whose own word it
/// begins; none when no list is called for.
fn lines(app: &App) -> Vec<Line> {
    // The words of a message that is edited stay its words.
    if !app.slash.open || app.editing.is_some() {
        return Vec::new();
    }
    let Some(typed) = typed(&app.text) else {
        return Vec::new();
    };
    let narrowed = |mut all: Vec<Line>| {
        all.retain(|l| found(typed, &l.word, &l.label));
        all.sort_by_key(|l| !l.word.starts_with(&typed.to_lowercase()));
        all
    };
    let mut all = narrowed(commands(app));
    all.extend(narrowed(prompts(app)));
    all.extend(narrowed(skills(app)));
    all
}

/// The line the keys are on: never one that cannot be done now.
fn chosen(lines: &[Line], at: usize) -> Option<usize> {
    let can = |i: &usize| !lines[*i].off;
    (at..lines.len())
        .find(can)
        .or_else(|| (0..lines.len()).find(can))
}

/// The person typed in the box: the list starts again at its first line. The prompts and the skills
/// are asked for with the first `/`.
pub fn changed(app: &mut App) {
    let open = typed(&app.text).is_some();
    app.slash = Page {
        open,
        ..Page::default()
    };
    if !open || app.state.pages.is_watched(SKILLS) {
        return;
    }
    if let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) {
        app.watch(Resource::new(
            PROMPTS,
            "list_saved_prompts",
            json!({}),
            &["saved_prompts_changed"],
        ));
        app.watch(Resource::new(
            SKILLS,
            "list_skills",
            json!({"bot": bot}),
            &["skills_changed"],
        ));
    }
}

/// Another conversation is opened.
pub fn forget(app: &mut App) {
    app.slash = Page::default();
    app.state.unwatch(PROMPTS);
    app.state.unwatch(SKILLS);
}

/// A key pressed in the box before the box reads it. True when the list took it.
pub fn key(app: &mut App, act: &mut Act, ev: &KeyEvent) -> bool {
    let m = ev.mods;
    if m.alt || m.cmd || m.ctrl || m.shift {
        return false;
    }
    let lines = lines(app);
    if lines.is_empty() {
        return false;
    }
    let at = chosen(&lines, app.slash.at);
    let by = match ev.key.as_str() {
        "ArrowDown" => 1,
        "ArrowUp" => lines.len() - 1,
        "Enter" | "Tab" => {
            if let Some(at) = at {
                pick(app, act, &lines[at].word, lines[at].run);
            }
            return true;
        }
        "Escape" => {
            app.slash.open = false;
            return true;
        }
        _ => return false,
    };
    if let Some(at) = at {
        let mut to = (at + by) % lines.len();
        while lines[to].off {
            to = (to + by) % lines.len();
        }
        app.slash.at = to;
        act.scroll_into_view(lines[to].key());
    }
    true
}

/// A line is chosen: what was typed goes, and it does what it says.
fn pick(app: &mut App, act: &mut Act, word: &str, run: Run) {
    app.slash.open = false;
    let (said, caret) = match run {
        Run::Skill => {
            let said = format!("Use the {word} skill: ");
            let end = said.len();
            (said, end)
        }
        Run::Prompt => settings_prompts::read(app.state.pages.get(PROMPTS))
            .iter()
            .find(|p| p.name == word)
            .map(SavedPrompt::filled)
            .unwrap_or_default(),
        _ => Default::default(),
    };
    app.type_composer(&said);
    act.focus(COMPOSER);
    act.set_caret(COMPOSER, caret);
    let as_palette = |app: &mut App, act: &mut Act, run| crate::palette::run_it(app, act, run);
    match run {
        Run::New => app.new_conversation(),
        Run::Temporary => as_palette(app, act, Do::Temporary),
        Run::Compact => app.compact(),
        Run::Model => app.toggle(Popover::Model),
        Run::Plan => app.toggle_plan_mode(),
        Run::Aside => as_palette(app, act, Do::Aside),
        Run::Find => as_palette(app, act, Do::Find),
        Run::Changes => as_palette(app, act, Do::Changes),
        Run::Attach => app.choose_files(act),
        Run::Picture => view::ask_windows(app),
        Run::Recording => app.choose_recording(act),
        Run::Meeting => crate::meeting::ask(app),
        Run::Teach => {
            if let Some(bot) = app.bot().map(|b| b.id.clone()) {
                crate::skills::teach(app, &bot);
            }
        }
        Run::MakeSkill => as_palette(app, act, Do::SkillFromChat),
        Run::Stop => app.stop(),
        Run::Prompt | Run::Skill => {}
    }
}

/// The list, when what is typed calls for one.
pub fn view(app: &App, k: &Tokens) -> Option<V> {
    let lines = lines(app);
    if lines.is_empty() {
        return None;
    }
    let at = chosen(&lines, app.slash.at);
    // The groups are named only where there are commands and others to tell apart.
    let named = lines.iter().any(|l| l.run.group() != Run::New.group());
    let head = if named {
        LEADING_SMALL + 2.0 * SPACE_1
    } else {
        0.0
    };
    let mut list = col().scroll_y().max_h(SPACE_2 + head + SEEN * CONTROL_H);
    let mut group = None;
    for (i, line) in lines.iter().enumerate() {
        let of = line.run.group();
        if named && group != Some(of) {
            list = list.child(heading(of, k));
        }
        group = Some(of);
        list = list.child(row(line, i, at == Some(i), k));
    }
    Some(over_box(
        k,
        BOX,
        LIST,
        "Commands, prompts and skills",
        |app| app.slash.open = false,
        list,
    ))
}

fn heading(name: &str, k: &Tokens) -> V {
    controls::words(name, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
        .weight(500)
        .role(Role::Heading)
        .pad_xy(SPACE_3, SPACE_1)
        .shrink(0.0)
}

/// A line of the list: what it does, and quiet words at its end, which give way first.
fn row(line: &Line, i: usize, chosen: bool, k: &Tokens) -> V {
    let quiet = if chosen { k.fg } else { k.fg_muted };
    let hint = controls::words(line.hint.as_str(), SIZE_SMALL, LEADING_SMALL, quiet);
    let row = weft::row()
        .key(line.key())
        .role(Role::Option)
        .label(line.label.as_str())
        .selected(chosen)
        .shrink(0.0)
        .w_full()
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .children(chosen.then(|| controls::chosen(k, LIST, &line.key())))
        .child(
            controls::words(line.label.as_str(), SIZE_UI, LEADING, k.fg)
                .min_w(0.0)
                .max_lines(1),
        )
        .child(
            weft::row()
                .min_w(0.0)
                .shrink(GIVES_WAY)
                .gap(SPACE_2)
                .align(Align::Center)
                .children(line.on.then(|| sign(Glyph::Check, SIZE_UI, k.fg)))
                .child(hint.min_w(0.0).max_lines(1)),
        );
    if line.off {
        return row.disabled(true).opacity(0.45);
    }
    let (word, run) = (line.word.clone(), line.run);
    row.cursor(Cursor::Pointer)
        .on_pointer_move_with(move |app: &mut App, act, _| {
            if app.slash.pointer.moved(act) {
                app.slash.at = i;
            }
        })
        .on_press_with(move |app: &mut App, act| pick(app, act, &word, run))
}
