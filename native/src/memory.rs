//! A bot's notes and its project's (`Memory.tsx`, `memory.ts`): the list with each note's first
//! line, a note opened in place (Save, Discard changes, the line that says it is unsaved), delete
//! that asks in the row, the history of a note with Restore, and the notes that are gone.
//!
//! What the service says is a watched resource under `memory:<whose>:` (`<whose>` is `bot:<id>` or
//! `project:<id>`: the list, the first line of each note, the notes that are gone, the versions of
//! the note whose history is shown). What the person typed is in `app.forms` under `notes:<whose>:`,
//! which no screen forgets: unsaved text outlives the screen and comes back with a line saying so.

use crate::addons::{self, Flow};
use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::routines::{disclosure, go_button, page, plain_button};
use crate::state::{Bot, Project};
use crate::times;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use weft::{Align, Cx, El, MenuItem, Role, TextAlign, col, row};

type V = El<App>;

// ---- The rules of the page (`memory.ts`) ----

/// A note's size as the panel shows it: bytes, then KiB.
pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}

/// What a note's row is titled with: its first line that has words, without the `#` of a heading.
/// Empty: the row shows the file name.
pub fn first_line(text: &str) -> String {
    let bare = |l: &str| {
        l.trim_start_matches(|c: char| c == '#' || c.is_whitespace())
            .trim()
            .to_owned()
    };
    text.split('\n')
        .map(bare)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// Whether a note matches a live filter query (case-insensitive substring in file name or first
/// preview line). An empty or whitespace-only query matches every note.
pub fn matches_filter(name: &str, first: &str, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty() || name.to_lowercase().contains(&q) || first.to_lowercase().contains(&q)
}

/// Formats a concise summary of a `forget_memory` dry-run preview or completed run.
pub fn forget_summary(
    removed_notes: &[String],
    redacted_transcripts: u64,
    applied: bool,
) -> String {
    let notes = format!(
        "{} {}",
        removed_notes.len(),
        if removed_notes.len() == 1 {
            "note"
        } else {
            "notes"
        }
    );
    let entries = format!(
        "{redacted_transcripts} {}",
        if redacted_transcripts == 1 {
            "transcript entry"
        } else {
            "transcript entries"
        }
    );
    if applied {
        format!("Removed {notes} and redacted {entries}.")
    } else {
        format!("Would remove {notes} and redact {entries}.")
    }
}

/// Whether the editor holds what the service does not have: `open` is the note's file name, `""`
/// for a new note, none for no editor; `saved` is the text the service has.
pub fn unsaved(open: Option<&str>, name: &str, text: &str, saved: &str) -> bool {
    match open {
        Some("") => !name.is_empty() || !text.is_empty(),
        Some(_) => text != saved,
        None => false,
    }
}

// ---- What the screen keeps ----

/// Whose notes: a bot's own, or a project's, which all its bots share.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Which {
    Bot(String),
    Project(String),
}

impl Which {
    /// `bot:<id>` or `project:<id>`: what keys are made of.
    fn id(&self) -> String {
        match self {
            Which::Bot(id) => format!("bot:{id}"),
            Which::Project(id) => format!("project:{id}"),
        }
    }

    fn fields(&self) -> Value {
        match self {
            Which::Bot(id) => json!({"bot": id}),
            Which::Project(id) => json!({"projectId": id}),
        }
    }

    /// The fields of a request about the note `name` (and `extra` besides).
    fn about(&self, name: &str, extra: &[(&str, &str)]) -> Value {
        let mut fields = self.fields();
        fields["name"] = json!(name);
        for (k, v) in extra {
            fields[*k] = json!(v);
        }
        fields
    }
}

/// What happens to one note's change when the service has answered.
#[derive(Debug, Clone)]
enum Then {
    Delete,
    Restore,
}

#[derive(Debug, Clone)]
struct Pending {
    key: String,
    name: String,
    then: Then,
}

/// A save that waits for the list to have the note before the editor moves to its row.
#[derive(Debug, Clone)]
struct Moving {
    key: String,
    name: String,
    text: String,
    /// The replies the list had when the save began.
    replies: u64,
}

#[derive(Debug, Clone)]
struct ForgetPreview {
    text: String,
    removed_notes: Vec<String>,
    redacted_transcripts: u64,
}

#[derive(Debug, Clone)]
struct ForgetPending {
    key: String,
    text: String,
    dry_run: bool,
}

#[derive(Debug, Default)]
struct Target {
    /// The note open in the editor: its file name, `""` for a new one.
    open: Option<String>,
    /// The text the service has of the open note.
    saved: String,
    /// The editor was kept from before the screen was left.
    restored: bool,
    /// The note just saved.
    done: String,
    deleting: String,
    history: String,
    /// `at`: the note it came from, `""` for the new one.
    error: Option<(String, String)>,
    /// The list and every first line were in once: from then on the rows show.
    listed: bool,
    reading: Option<String>,
    moving: Option<Moving>,
    pending: Vec<Pending>,
    forget_preview: Option<ForgetPreview>,
    forget_pending: Option<ForgetPending>,
    forget_status: String,
    forget_error: String,
    serial: u32,
}

/// Scope of an FTS5 `search_memory` query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchScope {
    /// Scoped to the active bot or project.
    #[default]
    Current,
    /// Searches all bots and projects globally.
    All,
}

/// One ranked search hit returned by `search_memory`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchHit {
    pub bot: Option<String>,
    pub project: Option<String>,
    pub name: String,
    pub modified_ms: i64,
    pub snippet: String,
}

#[derive(Deserialize)]
struct SearchResults {
    #[serde(default)]
    hits: Vec<SearchHit>,
}

/// Validates and constructs the `search_memory` request payload.
pub fn search_memory_fields(
    text: &str,
    bot: Option<&str>,
    project_id: Option<&str>,
    limit: u64,
) -> Result<Value, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err("Search query must be 1 to 200 bytes.".to_owned());
    }
    if bot.is_some() && project_id.is_some() {
        return Err("Specify either a bot or a project scope, not both.".to_owned());
    }
    let mut fields = serde_json::Map::new();
    fields.insert("text".to_owned(), json!(trimmed));
    fields.insert("limit".to_owned(), json!(limit.clamp(1, 200)));
    if let Some(b) = bot {
        fields.insert("bot".to_owned(), json!(b));
    }
    if let Some(p) = project_id {
        fields.insert("projectId".to_owned(), json!(p));
    }
    Ok(Value::Object(fields))
}

#[derive(Debug, Default)]
pub struct Page {
    targets: HashMap<String, Target>,
    pub search_scope: SearchScope,
    pub search_submitted: String,
    pub search_error: Option<String>,
}

const SEARCH_INPUT: &str = "memory:search:query";
const SEARCH_RES: &str = "memory:search:results";

fn list_key(id: &str) -> String {
    format!("memory:{id}:list")
}

fn deleted_key(id: &str) -> String {
    format!("memory:{id}:deleted")
}

fn first_key(id: &str, name: &str) -> String {
    format!("memory:{id}:first:{name}")
}

fn versions_prefix(id: &str) -> String {
    format!("memory:{id}:versions:")
}

fn read_key(id: &str) -> String {
    format!("memory:{id}:read")
}

fn name_key(id: &str) -> String {
    format!("notes:{id}:name")
}

fn text_key(id: &str) -> String {
    format!("notes:{id}:text")
}

fn filter_key(id: &str) -> String {
    format!("notes:{id}:filter")
}

fn forget_key(id: &str) -> String {
    format!("notes:{id}:forget")
}

fn target<'a>(app: &'a mut App, id: &str) -> &'a mut Target {
    app.memory.targets.entry(id.to_owned()).or_default()
}

/// The notes this screen shows: the bot's, then its project's; or a project's.
fn shown(app: &App) -> Vec<Which> {
    match app.screen {
        Screen::Memory => {
            let Some(bot) = app.bot() else {
                return Vec::new();
            };
            let mut all = vec![Which::Bot(bot.id.clone())];
            if let Some(project) = &bot.project {
                all.push(Which::Project(project.id.clone()));
            }
            all
        }
        Screen::ProjectMemory => app
            .project
            .iter()
            .map(|p| Which::Project(p.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn typed_name<'a>(app: &'a App, id: &str) -> &'a str {
    app.forms.value(&name_key(id), "")
}

fn typed_text<'a>(app: &'a App, id: &str) -> &'a str {
    app.forms.value(&text_key(id), "")
}

fn typed_filter<'a>(app: &'a App, id: &str) -> &'a str {
    app.forms.value(&filter_key(id), "")
}

fn typed_forget<'a>(app: &'a App, id: &str) -> &'a str {
    app.forms.value(&forget_key(id), "")
}

fn is_unsaved(app: &App, id: &str) -> bool {
    app.memory.targets.get(id).is_some_and(|t| {
        unsaved(
            t.open.as_deref(),
            typed_name(app, id),
            typed_text(app, id),
            &t.saved,
        )
    })
}

/// The editor shows `open` with `text`, as the service has it (a new note: nothing).
fn put(app: &mut App, id: &str, open: Option<String>, name: &str, text: &str, saved: &str) {
    app.forms.set(&name_key(id), name);
    app.forms.set(&text_key(id), text);
    let t = target(app, id);
    t.open = open;
    t.saved = saved.to_owned();
    t.restored = false;
    t.done.clear();
    t.error = None;
}

fn clear_editor(app: &mut App, id: &str) {
    put(app, id, None, "", "", "");
}

fn focus_later(app: &App, key: String) {
    app.later(move |_, act| {
        act.focus(key.as_str());
    });
}

/// The screen is shown: what it needs is asked for (`State::watch`, keys start `memory:`).
pub fn enter(app: &mut App) -> Vec<String> {
    app.memory.search_scope = SearchScope::Current;
    app.memory.search_submitted.clear();
    app.memory.search_error = None;
    for which in shown(app) {
        let id = which.id();
        let dirty = is_unsaved(app, &id);
        let t = target(app, &id);
        *t = Target {
            open: t.open.take(),
            saved: std::mem::take(&mut t.saved),
            restored: dirty,
            ..Target::default()
        };
        if !dirty {
            clear_editor(app, &id);
        }
        app.forms.forget(&filter_key(&id));
        app.forms.forget(&forget_key(&id));
        watch_lists(app, &which);
    }
    Vec::new()
}

const EVENTS: &[&str] = &["memory_changed"];

fn watch_lists(app: &mut App, which: &Which) {
    let id = which.id();
    app.watch(Resource::new(
        list_key(&id),
        "list_memory",
        which.fields(),
        EVENTS,
    ));
    app.watch(Resource::new(
        deleted_key(&id),
        "list_deleted_memory",
        which.fields(),
        EVENTS,
    ));
}

/// What the screen does when the service has said something: the first line of each note is asked
/// for, a note that was read opens, a change that went moves the editor or closes it.
/// Called as the window takes in what the service said.
pub fn sync(app: &mut App) {
    for which in shown(app) {
        let id = which.id();
        let notes = notes_of(app, &id);
        if let Some(notes) = &notes {
            for n in notes {
                if n.first.is_some() {
                    continue;
                }
                let key = first_key(&id, &n.name);
                if !app.state.pages.is_watched(&key) {
                    app.watch(Resource::new(
                        key,
                        "read_memory",
                        which.about(&n.name, &[]),
                        EVENTS,
                    ));
                }
            }
            let ready = notes.iter().all(|n| {
                n.first.is_some()
                    || app
                        .state
                        .pages
                        .fetched(&first_key(&id, &n.name))
                        .is_some_and(|f| f.value.is_some() || f.error.is_some())
            });
            if ready {
                target(app, &id).listed = true;
            }
        }
        sync_read(app, &id);
        sync_pending(app, &id);
        sync_moving(app, &id);
        sync_forget(app, &id);
    }
}

fn sync_read(app: &mut App, id: &str) {
    let Some(name) = app.memory.targets.get(id).and_then(|t| t.reading.clone()) else {
        return;
    };
    let key = read_key(id);
    if let Some(v) = app.state.pages.get(&key) {
        let text = v["text"].as_str().unwrap_or_default().to_owned();
        target(app, id).reading = None;
        put(app, id, Some(name), "", &text, &text);
        // The editor is of the note just opened: its own name is the file's.
        let open = app.memory.targets[id].open.clone().unwrap_or_default();
        app.forms.set(&name_key(id), &open);
        focus_later(app, text_key(id));
    } else if let Some(why) = app.state.pages.error(&key).map(str::to_owned) {
        let t = target(app, id);
        t.reading = None;
        t.error = Some((name, why));
    }
}

fn sync_pending(app: &mut App, id: &str) {
    let pending = std::mem::take(&mut target(app, id).pending);
    let mut waiting = Vec::new();
    for p in pending {
        let saves = &app.state.pages.saves;
        if let Some(why) = saves.error(&p.key).map(str::to_owned) {
            target(app, id).error = Some((p.name, why));
        } else if saves.output(&p.key).is_some() {
            let open = app.memory.targets[id].open.clone();
            match p.then {
                Then::Delete => {
                    if open.as_deref() == Some(p.name.as_str()) {
                        clear_editor(app, id);
                    }
                }
                Then::Restore => {
                    if open.as_deref() == Some(p.name.as_str()) {
                        let which = which_of(id);
                        read(app, &which, &p.name);
                    }
                }
            }
        } else {
            waiting.push(p);
        }
    }
    target(app, id).pending.extend(waiting);
}

fn sync_moving(app: &mut App, id: &str) {
    let Some(m) = app.memory.targets.get(id).and_then(|t| t.moving.clone()) else {
        return;
    };
    let saves = &app.state.pages.saves;
    if let Some(why) = saves.error(&m.key).map(str::to_owned) {
        let t = target(app, id);
        t.moving = None;
        t.error = Some((t.open.clone().unwrap_or_default(), why));
    } else if saves.output(&m.key).is_some() && app.state.pages.replies(&list_key(id)) > m.replies {
        target(app, id).moving = None;
        put(app, id, Some(m.name.clone()), &m.name, &m.text, &m.text);
        target(app, id).done = m.name;
        focus_later(app, text_key(id));
    }
}

fn sync_forget(app: &mut App, id: &str) {
    let Some(pending) = app
        .memory
        .targets
        .get(id)
        .and_then(|t| t.forget_pending.clone())
    else {
        return;
    };
    let saves = &app.state.pages.saves;
    if let Some(why) = saves.error(&pending.key).map(str::to_owned) {
        let t = target(app, id);
        t.forget_pending = None;
        t.forget_error = why;
    } else if let Some(out) = saves.output(&pending.key).cloned() {
        let removed_notes: Vec<String> = out["removedNotes"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let redacted_transcripts = out["redactedTranscripts"].as_u64().unwrap_or(0);
        if pending.dry_run {
            let t = target(app, id);
            t.forget_pending = None;
            t.forget_preview = Some(ForgetPreview {
                text: pending.text,
                removed_notes,
                redacted_transcripts,
            });
        } else {
            let open = app.memory.targets[id].open.clone();
            if let Some(open) = open
                && removed_notes.iter().any(|n| n == &open)
            {
                clear_editor(app, id);
            }
            app.forms.set(&forget_key(id), "");
            let t = target(app, id);
            t.forget_pending = None;
            t.forget_preview = None;
            t.forget_status = forget_summary(&removed_notes, redacted_transcripts, true);
        }
    }
}

fn which_of(id: &str) -> Which {
    match id.split_once(':') {
        Some(("project", rest)) => Which::Project(rest.to_owned()),
        Some((_, rest)) => Which::Bot(rest.to_owned()),
        None => Which::Bot(id.to_owned()),
    }
}

// ---- What the service says ----

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    name: String,
    bytes: u64,
    modified_ms: i64,
    #[serde(default)]
    first: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deleted {
    name: String,
    bytes: u64,
    at_ms: i64,
    by: String,
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    id: String,
    at_ms: i64,
    bytes: u64,
    by: String,
}

fn notes_of(app: &App, id: &str) -> Option<Vec<Note>> {
    let v = app.state.pages.get(&list_key(id))?;
    serde_json::from_value(v["notes"].clone()).ok()
}

fn deleted_of(app: &App, id: &str) -> Vec<Deleted> {
    app.state
        .pages
        .get(&deleted_key(id))
        .and_then(|v| serde_json::from_value(v["notes"].clone()).ok())
        .unwrap_or_default()
}

fn who(by: &str) -> &'static str {
    if by == "bot" { "the bot" } else { "you" }
}

// ---- Changes ----

/// A note is read and opens when it has come.
fn read(app: &mut App, which: &Which, name: &str) {
    let id = which.id();
    target(app, &id).reading = Some(name.to_owned());
    let key = read_key(&id);
    app.state.unwatch(&key);
    app.read_now(&key, "read_memory", which.about(name, &[]));
}

/// The lists and any legacy first lines are asked for again (Reload).
fn reload(app: &mut App, which: &Which) {
    let id = which.id();
    watch_lists(app, which);
    for n in notes_of(app, &id).unwrap_or_default() {
        if n.first.is_none() {
            app.watch(Resource::new(
                first_key(&id, &n.name),
                "read_memory",
                which.about(&n.name, &[]),
                EVENTS,
            ));
        }
    }
    let t = target(app, &id);
    t.error = None;
    let (open, dirty) = (t.open.clone(), is_unsaved(app, &id));
    if let Some(open) = open
        && !open.is_empty()
        && !dirty
    {
        read(app, which, &open);
    }
}

/// The resources a change makes stale, for `then`.
fn stale(app: &App, id: &str) -> Vec<String> {
    let mut keys = vec![list_key(id), deleted_key(id)];
    if let Some(t) = app.memory.targets.get(id)
        && !t.history.is_empty()
    {
        keys.push(format!("{}{}", versions_prefix(id), t.history));
    }
    keys
}

fn run(app: &mut App, which: &Which, name: &str, command: &str, fields: Value, then: Then) {
    let id = which.id();
    let t = target(app, &id);
    t.serial += 1;
    t.deleting.clear();
    t.error = None;
    let key = format!("memory:{id}:act:{}", t.serial);
    t.pending.push(Pending {
        key: key.clone(),
        name: name.to_owned(),
        then,
    });
    let then = stale(app, &id);
    let then: Vec<&str> = then.iter().map(String::as_str).collect();
    app.run(&key, command, fields, &then);
}

fn save(app: &mut App, which: &Which) {
    let id = which.id();
    let dirty = is_unsaved(app, &id);
    let Some(open) = app.memory.targets.get(&id).and_then(|t| t.open.clone()) else {
        return;
    };
    if !dirty && !open.is_empty() {
        return;
    }
    let name = if open.is_empty() {
        typed_name(app, &id).to_owned()
    } else {
        open
    };
    let text = typed_text(app, &id).to_owned();
    let replies = app.state.pages.replies(&list_key(&id));
    let t = target(app, &id);
    t.serial += 1;
    t.error = None;
    t.done.clear();
    let key = format!("memory:{id}:save:{}", t.serial);
    t.moving = Some(Moving {
        key: key.clone(),
        name: name.clone(),
        text: text.clone(),
        replies,
    });
    let then = stale(app, &id);
    let then: Vec<&str> = then.iter().map(String::as_str).collect();
    app.run(
        &key,
        "write_memory",
        which.about(&name, &[("text", &text)]),
        &then,
    );
}

fn discard(app: &mut App, which: &Which) {
    let id = which.id();
    let Some(t) = app.memory.targets.get(&id) else {
        return;
    };
    if t.open.as_deref() == Some("") {
        clear_editor(app, &id);
        focus_later(app, format!("{id}-add"));
    } else {
        let (open, saved) = (t.open.clone(), t.saved.clone());
        let name = open.clone().unwrap_or_default();
        put(app, &id, open, &name, &saved, &saved);
        focus_later(app, text_key(&id));
    }
}

fn new_note(app: &mut App, which: &Which) {
    let id = which.id();
    put(app, &id, Some(String::new()), "", "", "");
    focus_later(app, name_key(&id));
}

fn show_history(app: &mut App, which: &Which, name: &str) {
    let id = which.id();
    app.state.unwatch(&versions_prefix(&id));
    let t = target(app, &id);
    if t.history == name {
        t.history.clear();
        return;
    }
    t.history = name.to_owned();
    app.watch(Resource::new(
        format!("{}{name}", versions_prefix(&id)),
        "list_memory_versions",
        which.about(name, &[]),
        EVENTS,
    ));
}

fn forget_request(app: &mut App, which: &Which, dry_run: bool) {
    let Which::Bot(bot) = which else {
        return;
    };
    let id = which.id();
    if app
        .memory
        .targets
        .get(&id)
        .is_some_and(|t| t.forget_pending.is_some())
    {
        return;
    }
    let text = if dry_run {
        typed_forget(app, &id).trim().to_owned()
    } else {
        let Some(preview) = app
            .memory
            .targets
            .get(&id)
            .and_then(|t| t.forget_preview.as_ref())
        else {
            return;
        };
        if preview.removed_notes.is_empty() && preview.redacted_transcripts == 0 {
            return;
        }
        preview.text.clone()
    };
    if text.is_empty() || text.len() > 200 {
        return;
    }
    let t = target(app, &id);
    t.serial += 1;
    t.forget_error.clear();
    t.forget_status.clear();
    if dry_run {
        t.forget_preview = None;
    }
    let key = format!("memory:{id}:forget:{}", t.serial);
    t.forget_pending = Some(ForgetPending {
        key: key.clone(),
        text: text.clone(),
        dry_run,
    });
    let fields = json!({"bot": bot, "text": text, "dryRun": dry_run});
    if dry_run {
        app.run(&key, "forget_memory", fields, &[]);
    } else {
        let then = stale(app, &id);
        let then: Vec<&str> = then.iter().map(String::as_str).collect();
        app.run(&key, "forget_memory", fields, &then);
    }
}

// ---- Drawing ----

struct Part<'a> {
    app: &'a App,
    cx: &'a Cx<'a>,
    k: &'a Tokens,
    which: Which,
    id: String,
    /// The editor holds text the service does not have.
    dirty: bool,
}

impl Part<'_> {
    fn target(&self) -> Option<&Target> {
        self.app.memory.targets.get(&self.id)
    }

    fn open(&self) -> Option<&str> {
        self.target().and_then(|t| t.open.as_deref())
    }

    fn error_at(&self, at: &str) -> Option<V> {
        let (from, why) = self.target()?.error.as_ref()?;
        (from == at).then(|| addons::error_line(self.k, why).key(format!("{}-error-{at}", self.id)))
    }
}

/// What an installed agent is given of the notes, by how it is run: `cli <name>` is started
/// for each turn and given none, and only `claude` and `codex` have Bate's tools to read them with.
fn agent_notes(command: &[String]) -> &'static str {
    let word = |at: usize| command.get(at).map(String::as_str);
    match (word(0), word(1)) {
        (Some("cli"), Some("claude" | "codex")) => {
            "This agent is not given these notes when it starts. It can read and write the bot's own through Bate's tools, not the project's. It also keeps a memory of its own."
        }
        (Some("cli"), _) => {
            "This agent is not given these notes or the project's: it keeps a memory of its own."
        }
        _ => {
            "An installed agent is given these notes and the project's when a new conversation starts, so a change reaches it in the next one. It also keeps a memory of its own."
        }
    }
}

/// The notes of a bot, as the bot's page shows them: under an installed agent's banner, the bot's
/// own, then its project's.
pub fn body(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let mut flow = Flow::new();
    if let Some(command) = &bot.agent {
        flow.p(forms_banner(k, agent_notes(command)));
    }
    section(
        &mut flow,
        (app, cx, k),
        Which::Bot(bot.id.clone()),
        &format!("{}'s notes", bot.name),
        "Only this bot reads them, at the start of every turn.",
    );
    if let Some(project) = &bot.project {
        section(
            &mut flow,
            (app, cx, k),
            Which::Project(project.id.clone()),
            "Project notes",
            "Every bot in this project reads them, and can add to them.",
        );
    }
    search_section(&mut flow, app, cx, k, Which::Bot(bot.id.clone()));
    page("memory-page", flow.col())
}

/// The notes of a project, as its own page's body.
pub fn project_body(app: &App, cx: &Cx, k: &Tokens, project: &Project) -> V {
    let mut flow = Flow::new();
    section(
        &mut flow,
        (app, cx, k),
        Which::Project(project.id.clone()),
        "Project notes",
        "Every bot in this project reads them, and can add to them.",
    );
    search_section(&mut flow, app, cx, k, Which::Project(project.id.clone()));
    page("memory-page", flow.col())
}

fn run_search(app: &mut App, default_which: &Which) {
    let query = app.forms.value(SEARCH_INPUT, "").to_owned();
    let (bot, project_id) = match app.memory.search_scope {
        SearchScope::Current => match default_which {
            Which::Bot(b) => (Some(b.as_str()), None),
            Which::Project(p) => (None, Some(p.as_str())),
        },
        SearchScope::All => (None, None),
    };
    match search_memory_fields(&query, bot, project_id, 50) {
        Ok(fields) => {
            app.memory.search_error = None;
            app.memory.search_submitted = query.trim().to_owned();
            app.state.unwatch(SEARCH_RES);
            app.read_now(SEARCH_RES, "search_memory", fields);
        }
        Err(why) => {
            app.memory.search_error = Some(why);
        }
    }
}

fn clear_search(app: &mut App) {
    app.forms.set(SEARCH_INPUT, "");
    app.memory.search_submitted.clear();
    app.memory.search_error = None;
    app.state.unwatch(SEARCH_RES);
}

fn hit_owner_label(app: &App, hit: &SearchHit) -> String {
    if let Some(bot_id) = &hit.bot {
        app.state
            .bots
            .iter()
            .find(|b| b.id == *bot_id)
            .map_or_else(|| bot_id.clone(), |b| b.name.clone())
    } else if let Some(proj_id) = &hit.project {
        app.state
            .projects
            .iter()
            .find(|p| p.id == *proj_id)
            .map_or_else(
                || format!("Project {proj_id}"),
                |p| format!("Project: {}", p.name),
            )
    } else {
        "Memory".to_owned()
    }
}

fn search_section(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens, default_which: Which) {
    let current_label = match &default_which {
        Which::Bot(_) => "This bot",
        Which::Project(_) => "This project",
    };
    let scope_val = match app.memory.search_scope {
        SearchScope::Current => "current",
        SearchScope::All => "all",
    };
    let w_scope = default_which.clone();
    let scope_select = forms::select(
        app,
        cx,
        "memory:search:scope",
        "Search scope",
        &[("current", current_label), ("all", "All memory")],
        scope_val,
        move |app, value| {
            app.memory.search_scope = if value == "all" {
                SearchScope::All
            } else {
                SearchScope::Current
            };
            if !app.forms.value(SEARCH_INPUT, "").trim().is_empty() {
                run_search(app, &w_scope);
            }
        },
    )
    .w(CONTROL_W_SHORT + SPACE_5);

    flow.push(
        SPACE_5,
        SPACE_2,
        row()
            .gap(SPACE_3)
            .align(Align::Center)
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .child(
                        words("Search memory", SIZE_UI, LEADING, k.fg_muted)
                            .weight(500)
                            .role(Role::Heading),
                    )
                    .child(addons::small(
                        k,
                        "Full-text search across note titles and contents.",
                    )),
            )
            .child(scope_select),
    );

    let query = app.forms.value(SEARCH_INPUT, "");
    let w_submit = default_which.clone();
    let w_btn = default_which.clone();
    let mut bar = row()
        .key("memory-search-bar")
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            forms::field(app, k, SEARCH_INPUT, "Search memory", "")
                .placeholder("Search notes by keyword…")
                .max_len(200)
                .on_submit(move |app: &mut App, _| run_search(app, &w_submit))
                .build(cx)
                .w(0.0)
                .grow(1.0),
        )
        .child(
            forms::action(
                k,
                "memory-search-go",
                "Search",
                Kind::Primary,
                false,
                !query.trim().is_empty(),
            )
            .on_press(move |app: &mut App| run_search(app, &w_btn)),
        );
    if !query.is_empty() || !app.memory.search_submitted.is_empty() {
        bar = bar.child(
            forms::action(k, "memory-search-clear", "Clear", Kind::Fill, false, true)
                .on_press(|app: &mut App| clear_search(app)),
        );
    }
    flow.push(SPACE_1, SPACE_2, bar);

    if let Some(why) = app
        .memory
        .search_error
        .as_deref()
        .or_else(|| app.state.pages.error(SEARCH_RES))
    {
        flow.p(addons::error_line(k, why).key("memory-search-error"));
        return;
    }
    if app.memory.search_submitted.is_empty() {
        return;
    }
    let Some(res) = app.state.pages.value::<SearchResults>(SEARCH_RES) else {
        flow.p(addons::note(k, "Searching memory…"));
        return;
    };
    if res.hits.is_empty() {
        flow.p(addons::note(
            k,
            &format!("No memory matches for “{}”.", app.memory.search_submitted),
        ));
        return;
    }
    let visible_targets = shown(app);
    let tiles: Vec<V> = res
        .hits
        .iter()
        .enumerate()
        .map(|(idx, hit)| {
            let owner = hit_owner_label(app, hit);
            let when = times::day_time(&app.zone, hit.modified_ms, app.now);
            let meta = format!("{owner} · {when}");
            let mut lines = vec![addons::small(k, &meta)];
            if !hit.snippet.trim().is_empty() {
                lines.push(words(&hit.snippet, SIZE_SMALL, LEADING_SMALL, k.fg));
            }
            let hit_which = hit
                .bot
                .as_ref()
                .map(|b| Which::Bot(b.clone()))
                .or_else(|| hit.project.as_ref().map(|p| Which::Project(p.clone())));
            let mut actions = Vec::new();
            if let Some(w) = hit_which
                && visible_targets.contains(&w)
            {
                let dirty = is_unsaved(app, &w.id());
                let name = hit.name.clone();
                actions.push(
                    forms::action(
                        k,
                        format!("memory-search-open-{idx}"),
                        "Open",
                        Kind::Fill,
                        true,
                        !dirty,
                    )
                    .label(format!("Open {}", hit.name))
                    .on_press(move |app: &mut App| read(app, &w, &name)),
                );
            }
            addons::tile(
                k,
                format!("memory-search-hit-{idx}"),
                addons::tile_line(addons::what(k, &hit.name, lines), actions),
                Vec::new(),
            )
        })
        .collect();
    flow.push(
        SPACE_2,
        SPACE_2,
        addons::rows(tiles).key("memory-search-hits"),
    );
}

/// `.banner`: a line on a well.
fn forms_banner(k: &Tokens, s: &str) -> V {
    col()
        .role(Role::Status)
        .pad_xy(SPACE_4, SPACE_3)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .child(words(s, SIZE_UI, LEADING, k.fg))
}

/// One `<Memory target>`: its heading and buttons, the list, the notes that are gone.
fn section(
    flow: &mut Flow,
    (app, cx, k): (&App, &Cx, &Tokens),
    which: Which,
    title: &str,
    about: &str,
) {
    let id = which.id();
    let part = Part {
        app,
        cx,
        k,
        id: id.clone(),
        dirty: is_unsaved(app, &id),
        which: which.clone(),
    };
    let pages = &app.state.pages;
    let notes = notes_of(app, &id);
    let t = part.target();
    let open = part.open().map(str::to_owned);
    // A note opened and then gone from the folder still shows its row, so its text is not out of sight.
    let rows: Option<Vec<Note>> = notes.filter(|_| t.is_some_and(|t| t.listed)).map(|mut n| {
        if let Some(open) = open.as_deref().filter(|o| !o.is_empty())
            && !n.iter().any(|x| x.name == open)
        {
            n.push(Note {
                name: open.to_owned(),
                bytes: 0,
                modified_ms: 0,
                first: Some(String::new()),
            });
        }
        n
    });
    let empty = rows.as_ref().is_some_and(Vec::is_empty) && open.as_deref() != Some("");
    let list_error = pages.error(&list_key(&id));

    let mut buttons = Vec::new();
    if rows.is_some() && !empty {
        let w = which.clone();
        buttons.push(
            controls::small(k, format!("{id}-add"), "New note", "New note", part.dirty)
                .on_press(move |app: &mut App| new_note(app, &w)),
        );
    }
    let w = which.clone();
    buttons.push(
        controls::ghost(k, format!("{id}-reload"), "Reload", "Reload", false)
            .on_press(move |app: &mut App| reload(app, &w)),
    );
    flow.push(
        SPACE_5,
        SPACE_2,
        row()
            .gap(SPACE_3)
            .align(Align::Center)
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .child(
                        words(title, SIZE_UI, LEADING, k.fg_muted)
                            .weight(500)
                            .role(Role::Heading),
                    )
                    .child(addons::small(k, about)),
            )
            .child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .shrink(0.0)
                    .children(buttons),
            ),
    );
    if let Some(why) = list_error {
        flow.p(addons::error_line(k, why).key(format!("{id}-list-error")));
    }
    match &rows {
        None => {
            if list_error.is_none() {
                flow.p(addons::note(k, "Loading notes…"));
            }
        }
        Some(_) if empty => {
            let w = which.clone();
            flow.push(
                SPACE_2,
                SPACE_2,
                col()
                    .align(Align::Center)
                    .gap(SPACE_2)
                    .child(
                        words(
                            if matches!(which, Which::Bot(_)) {
                                "No notes yet. The bot writes its own, or add one."
                            } else {
                                "No notes yet. The project's bots write them, or add one."
                            },
                            SIZE_UI,
                            LEADING,
                            k.fg_muted,
                        )
                        .text_align(TextAlign::Center),
                    )
                    .child(
                        plain_button(k, &format!("{id}-add"), "New note")
                            .on_press(move |app: &mut App| new_note(app, &w)),
                    ),
            );
        }
        Some(rows) => {
            let filter = typed_filter(app, &id);
            if !rows.is_empty() {
                let mut bar = addons::find(
                    cx,
                    app,
                    k,
                    &filter_key(&id),
                    "Filter notes",
                    "Filter notes…",
                )
                .key(format!("{id}-filter-bar"));
                if !filter.is_empty() {
                    let clear_id = id.clone();
                    bar = bar.child(
                        forms::action(
                            k,
                            format!("{id}-filter-clear"),
                            "Clear",
                            Kind::Fill,
                            true,
                            true,
                        )
                        .on_press(move |app: &mut App| {
                            app.forms.set(&filter_key(&clear_id), "");
                        }),
                    );
                }
                flow.push(0.0, SPACE_1, bar);
            }
            let visible: Vec<&Note> = rows
                .iter()
                .filter(|n| matches_filter(&n.name, &note_first(app, &id, n), filter))
                .collect();
            let mut tiles = Vec::new();
            if open.as_deref() == Some("") {
                tiles.push(addons::tile(
                    k,
                    format!("{id}-new"),
                    editor_form(cx, &part),
                    Vec::new(),
                ));
            }
            for n in &visible {
                tiles.push(note_row(cx, &part, n));
            }
            if !tiles.is_empty() {
                flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
            }
            if visible.is_empty() && !filter.trim().is_empty() {
                flow.p(addons::note(
                    k,
                    &format!("No notes match “{}”.", filter.trim()),
                ));
            }
        }
    }
    let gone = deleted_of(app, &id);
    if !gone.is_empty() {
        flow.push(SPACE_3, 0.0, deleted_list(&part, &gone));
    }
    if matches!(which, Which::Bot(_)) {
        flow.push(SPACE_3, 0.0, forget_section(cx, &part));
    }
}

fn note_row(cx: &Cx, part: &Part, n: &Note) -> V {
    let (k, id) = (part.k, &part.id);
    let first = note_first(part.app, id, n);
    let is_open = part.open() == Some(n.name.as_str());
    let title = if first.is_empty() { &n.name } else { &first };
    let mut small = String::new();
    if !first.is_empty() {
        small.push_str(&format!("{}, ", n.name));
    }
    if n.modified_ms != 0 {
        small.push_str(&format!(
            "{}, {}",
            size(n.bytes),
            times::day_time(&part.app.zone, n.modified_ms, part.app.now)
        ));
    } else {
        small.push_str("not in the list");
    }
    let deleting = part.target().is_some_and(|t| t.deleting == n.name);
    let which = part.which.clone();
    let name = n.name.clone();
    let actions: Vec<V> = if deleting {
        let (w1, n1) = (which.clone(), name.clone());
        let (w2, n2) = (which.clone(), name.clone());
        let _ = (&w2, &n2);
        vec![
            words(format!("Delete {name}?"), SIZE_UI, LEADING, k.fg),
            forms::action(
                k,
                format!("{id}-{name}-delete-yes"),
                "Delete",
                Kind::Danger,
                true,
                true,
            )
            .on_press(move |app: &mut App| {
                run(
                    app,
                    &w1,
                    &n1,
                    "delete_memory",
                    w1.about(&n1, &[]),
                    Then::Delete,
                )
            }),
            addons::button(k, format!("{id}-{name}-delete-no"), "Cancel", "Cancel")
                .on_press(move |app: &mut App| target(app, &w2.id()).deleting.clear()),
        ]
    } else {
        let (w1, n1) = (which.clone(), name.clone());
        let (w2, n2) = (which.clone(), name.clone());
        let (w3, n3) = (which.clone(), name.clone());
        let history = part.target().is_some_and(|t| t.history == n.name);
        vec![
            forms::action(
                k,
                format!("{id}-{name}-open"),
                if is_open { "Close" } else { "Open" },
                Kind::Fill,
                true,
                !part.dirty,
            )
            .label(format!("{} {name}", if is_open { "Close" } else { "Open" }))
            .expanded(is_open)
            .on_press(move |app: &mut App| {
                if is_open {
                    clear_editor(app, &w1.id());
                } else {
                    read(app, &w1, &n1);
                }
            }),
            addons::row_menu(
                part.app,
                part.cx,
                k,
                &format!("{id}-{name}"),
                &name,
                vec![
                    MenuItem::new(if history { "Hide history" } else { "History" })
                        .on_press(move |app: &mut App| show_history(app, &w2, &n2)),
                    MenuItem::new("Delete").on_press(move |app: &mut App| {
                        target(app, &w3.id()).deleting = n3.clone();
                    }),
                ],
            ),
        ]
    };
    let mut more = Vec::new();
    if is_open {
        more.push(editor_form(cx, part));
    } else if let Some(e) = part.error_at(&n.name) {
        more.push(e);
    }
    if part.target().is_some_and(|t| t.history == n.name) {
        more.push(versions(part, &n.name));
    }
    addons::tile(
        k,
        format!("{id}-{}", n.name),
        addons::tile_line(
            addons::what(k, title, vec![addons::small(k, &small)]),
            actions,
        ),
        more,
    )
}

/// The first line of a note: prefers `n.first` from `list_memory`, falling back to legacy
/// `read_memory` watch when absent.
fn note_first(app: &App, id: &str, n: &Note) -> String {
    match &n.first {
        Some(first) => first.clone(),
        None => app_first(app, id, &n.name),
    }
}

/// The first line of a note, as read; empty until it is, and when it cannot be.
fn app_first(app: &App, id: &str, name: &str) -> String {
    app.state
        .pages
        .get(&first_key(id, name))
        .and_then(|v| v["text"].as_str())
        .map(first_line)
        .unwrap_or_default()
}

/// The note's `<form class="fields stack">`: its name when it is new, its text, Save, Discard
/// changes, and the lines that say how it stands.
fn editor_form(cx: &Cx, part: &Part) -> V {
    let (app, k, id) = (part.app, part.k, &part.id);
    let new = part.open() == Some("");
    let mut flow = Flow::new();
    if new {
        let w = part.which.clone();
        let key = name_key(id);
        flow.push(
            SPACE_3,
            SPACE_3,
            col()
                .gap(SPACE_1)
                .child(words("Name", SIZE_UI, LEADING, k.fg))
                .child(
                    forms::field(app, k, &key, "Name", "")
                        .on_submit(move |app: &mut App, _| save(app, &w)).build(cx),
                )
                .child(addons::inline(
                    k,
                    "A file name ending in .md, at most 100 bytes, not starting with a dot, without /.",
                )),
        );
    }
    let text_label = "Text";
    flow.push(
        SPACE_3,
        SPACE_3,
        col()
            .gap(SPACE_1)
            .child(words(text_label, SIZE_UI, LEADING, k.fg))
            .child(forms::area(app, k, &text_key(id), text_label, "", 12).build(cx))
            .child(addons::inline(k, "A note is at most 64 KiB.")),
    );
    let t = part.target();
    let w = part.which.clone();
    let can_save = part.dirty || new;
    let save_button = go_button(k, &format!("{id}-save"), "Save", can_save, move |app| {
        save(app, &w)
    });
    let mut actions = weft::wrap_row()
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .align(Align::Center)
        .child(save_button);
    if part.dirty {
        let w = part.which.clone();
        actions = actions.child(
            forms::action(
                k,
                format!("{id}-discard"),
                "Discard changes",
                Kind::Fill,
                false,
                true,
            )
            .on_press(move |app: &mut App| discard(app, &w)),
        );
    }
    let saved = t
        .is_some_and(|t| !t.done.is_empty() && Some(t.done.as_str()) == part.open() && !part.dirty);
    actions = actions.child(
        words(
            if saved { "Saved" } else { "" },
            SIZE_UI,
            LEADING,
            k.fg_muted,
        )
        .key(format!("{id}-saved")),
    );
    if part.dirty {
        let restored = t.is_some_and(|t| t.restored);
        actions = actions.child(words(
            format!(
                "Unsaved{}. Save or discard before opening another note.",
                if restored {
                    ", kept from before you left this tab"
                } else {
                    ""
                }
            ),
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ));
    }
    flow.push(0.0, 0.0, actions);
    if let Some(e) = part.error_at(part.open().unwrap_or_default()) {
        flow.p(e);
    }
    flow.col().key(format!("{id}-form")).label(
        part.open()
            .filter(|o| !o.is_empty())
            .unwrap_or("New note")
            .to_owned(),
    )
}

/// The earlier versions of one note, newest first, each with Restore. A deleted note has them too.
fn versions(part: &Part, name: &str) -> V {
    let (app, k, id) = (part.app, part.k, &part.id);
    let key = format!("{}{name}", versions_prefix(id));
    let pages = &app.state.pages;
    let mut inner = col().pad_edges(weft::Edges {
        top: 0.0,
        right: 0.0,
        bottom: SPACE_1,
        left: SPACE_5,
    });
    inner = if let Some(why) = pages.error(&key) {
        inner.child(addons::error_line(k, why).pad_xy(0.0, SPACE_2))
    } else if let Some(v) = pages.get(&key) {
        let list: Vec<Version> = serde_json::from_value(v["versions"].clone()).unwrap_or_default();
        if list.is_empty() {
            inner.child(
                addons::note(k, "No earlier versions yet. One is kept each time this note is replaced or deleted.")
                    .pad_xy(0.0, SPACE_2),
            )
        } else {
            let tiles = list
                .iter()
                .map(|v| {
                    let day = times::day_time(&app.zone, v.at_ms, app.now);
                    let (w, n, version) = (part.which.clone(), name.to_owned(), v.id.clone());
                    addons::tile(
                        k,
                        format!("{id}-{name}-v-{}", v.id),
                        addons::tile_line(
                            addons::what_of(vec![
                                words(day.clone(), SIZE_UI, LEADING, k.fg),
                                addons::small(
                                    k,
                                    &format!("{}, changed by {}", size(v.bytes), who(&v.by)),
                                ),
                            ]),
                            vec![
                                forms::action(
                                    k,
                                    format!("{id}-{name}-restore-{}", v.id),
                                    "Restore",
                                    Kind::Fill,
                                    true,
                                    !part.dirty,
                                )
                                .label(format!("Restore the version of {name} from {day}"))
                                .on_press(move |app: &mut App| {
                                    run(
                                        app,
                                        &w,
                                        &n,
                                        "restore_memory_version",
                                        w.about(&n, &[("version", &version)]),
                                        Then::Restore,
                                    )
                                }),
                            ],
                        ),
                        Vec::new(),
                    )
                })
                .collect();
            inner
                .child(addons::inline(k, "Earlier versions"))
                .child(addons::rows(tiles).label(format!("Earlier versions of {name}")))
        }
    } else {
        inner.child(addons::note(k, "Loading versions…").pad_xy(0.0, SPACE_2))
    };
    inner.key(format!("{id}-{name}-versions"))
}

/// `<details class="deleted">`: the notes that are gone, each with Restore and its history.
fn deleted_list(part: &Part, gone: &[Deleted]) -> V {
    let (app, k, id) = (part.app, part.k, &part.id);
    disclosure(
        app,
        k,
        &format!("{id}-deleted"),
        &format!("Deleted notes ({})", gone.len()),
        SPACE_1,
        vec![addons::summary_text(
            k,
            &format!("Deleted notes ({})", gone.len()),
        )],
        || {
            let tiles = gone
                .iter()
                .map(|n| {
                    let (w, name, version) = (part.which.clone(), n.name.clone(), n.id.clone());
                    let (hw, hn) = (part.which.clone(), n.name.clone());
                    let history = part.target().is_some_and(|t| t.history == n.name);
                    let mut more = Vec::new();
                    if let Some(e) = part.error_at(&n.name) {
                        more.push(e);
                    }
                    if history {
                        more.push(versions(part, &n.name));
                    }
                    addons::tile(
                        k,
                        format!("{id}-gone-{}", n.name),
                        addons::tile_line(
                            addons::what(
                                k,
                                &n.name,
                                vec![addons::small(
                                    k,
                                    &format!(
                                        "{}, last changed by {}, {}",
                                        size(n.bytes),
                                        who(&n.by),
                                        times::day_time(&app.zone, n.at_ms, app.now)
                                    ),
                                )],
                            ),
                            vec![
                                forms::action(
                                    k,
                                    format!("{id}-gone-{}-restore", n.name),
                                    "Restore",
                                    Kind::Fill,
                                    true,
                                    !part.dirty,
                                )
                                .label(format!("Restore {}", n.name))
                                .on_press(move |app: &mut App| {
                                    run(
                                        app,
                                        &w,
                                        &name,
                                        "restore_memory_version",
                                        w.about(&name, &[("version", &version)]),
                                        Then::Restore,
                                    )
                                }),
                                addons::row_menu(
                                    app,
                                    part.cx,
                                    k,
                                    &format!("{id}-gone-{}", n.name),
                                    &n.name,
                                    vec![
                                        MenuItem::new(if history {
                                            "Hide history"
                                        } else {
                                            "History"
                                        })
                                        .on_press(move |app: &mut App| show_history(app, &hw, &hn)),
                                    ],
                                ),
                            ],
                        ),
                        more,
                    )
                })
                .collect();
            vec![addons::rows(tiles).pad_xy(0.0, SPACE_2)]
        },
        |_| {},
    )
}

/// Two-step "Forget a topic…" disclosure for a bot: dry-run preview first, then explicit confirm.
fn forget_section(cx: &Cx, part: &Part) -> V {
    let (app, k, id) = (part.app, part.k, &part.id);
    disclosure(
        app,
        k,
        &format!("{id}-forget"),
        "Forget a topic…",
        SPACE_1,
        vec![addons::summary_text(k, "Forget a topic…")],
        || {
            let mut items = vec![
                addons::note(
                    k,
                    "Removes matching notes (keeping an earlier version) and redacts matching transcript entries for this bot.",
                )
                .pad_xy(0.0, SPACE_1),
            ];
            let topic = typed_forget(app, id);
            let trimmed = topic.trim();
            let t = part.target();
            let busy = t.is_some_and(|t| t.forget_pending.is_some());
            let has_preview = t.is_some_and(|t| t.forget_preview.is_some());
            let can_preview = !busy && !trimmed.is_empty() && trimmed.len() <= 200;

            let fkey = forget_key(id);
            let tid = id.clone();
            let w_submit = part.which.clone();
            let field = forms::field(app, k, &fkey, "Topic to forget", "")
                .placeholder("Topic to forget…")
                .max_len(200)
                .on_change(move |app: &mut App, _, new| {
                    app.forms.set(&fkey, new);
                    let t = target(app, &tid);
                    t.forget_preview = None;
                    t.forget_error.clear();
                    t.forget_status.clear();
                })
                .on_submit(move |app: &mut App, _| forget_request(app, &w_submit, true))
                .build(cx)
                .w(0.0)
                .grow(1.0);

            let w_prev = part.which.clone();
            let preview_btn = forms::action(
                k,
                format!("{id}-forget-preview"),
                if busy && !has_preview {
                    "Previewing…"
                } else {
                    "Preview"
                },
                Kind::Fill,
                false,
                can_preview,
            )
            .on_press(move |app: &mut App| forget_request(app, &w_prev, true));

            items.push(
                row()
                    .pad_xy(0.0, SPACE_1)
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(field)
                    .child(preview_btn),
            );

            if let Some(t) = t {
                if !t.forget_error.is_empty() {
                    items.push(
                        addons::error_line(k, &t.forget_error)
                            .key(format!("{id}-forget-error"))
                            .pad_xy(0.0, SPACE_1),
                    );
                }
                if !t.forget_status.is_empty() {
                    items.push(
                        addons::note(k, &t.forget_status)
                            .role(Role::Status)
                            .key(format!("{id}-forget-status"))
                            .pad_xy(0.0, SPACE_1),
                    );
                }
                if let Some(preview) = &t.forget_preview {
                    let nothing =
                        preview.removed_notes.is_empty() && preview.redacted_transcripts == 0;
                    let summary = if nothing {
                        format!("Nothing matches “{}”.", preview.text)
                    } else {
                        forget_summary(&preview.removed_notes, preview.redacted_transcripts, false)
                    };
                    items.push(addons::note(k, &summary).pad_xy(0.0, SPACE_1));
                    if !preview.removed_notes.is_empty() {
                        let tiles = preview
                            .removed_notes
                            .iter()
                            .map(|name| {
                                addons::tile(
                                    k,
                                    format!("{id}-forget-hit-{name}"),
                                    addons::tile_line(
                                        addons::what(k, name, Vec::new()),
                                        Vec::new(),
                                    ),
                                    Vec::new(),
                                )
                            })
                            .collect();
                        items.push(addons::rows(tiles).pad_xy(0.0, SPACE_1));
                    }
                    let w_go = part.which.clone();
                    let cancel_id = id.clone();
                    items.push(
                        weft::wrap_row()
                            .pad_xy(0.0, SPACE_1)
                            .gap(SPACE_2)
                            .line_gap(SPACE_2)
                            .align(Align::Center)
                            .child(
                                forms::action(
                                    k,
                                    format!("{id}-forget-confirm"),
                                    if busy { "Forgetting…" } else { "Forget" },
                                    Kind::Danger,
                                    true,
                                    !busy && !nothing,
                                )
                                .on_press(move |app: &mut App| forget_request(app, &w_go, false)),
                            )
                            .child(
                                forms::action(
                                    k,
                                    format!("{id}-forget-cancel"),
                                    "Cancel",
                                    Kind::Fill,
                                    true,
                                    !busy,
                                )
                                .on_press(move |app: &mut App| {
                                    target(app, &cancel_id).forget_preview = None;
                                }),
                            ),
                    );
                }
            }
            items
        },
        |_| {},
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_bytes_then_kib() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KiB");
    }

    #[test]
    fn a_note_is_titled_by_its_first_line_with_words() {
        assert_eq!(first_line("# Build\n\nrun make"), "Build");
        assert_eq!(first_line("\n\n  Prefers tabs  \nmore"), "Prefers tabs");
        assert_eq!(first_line("#\n\n"), "");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn the_editor_holds_unsaved_text_only_when_it_differs_from_the_services() {
        assert!(!unsaved(None, "", "", ""));
        assert!(!unsaved(Some("a.md"), "a.md", "x", "x"));
        assert!(unsaved(Some("a.md"), "a.md", "xy", "x"));
        assert!(!unsaved(Some(""), "", "", ""));
        assert!(unsaved(Some(""), "a.md", "", ""));
    }

    #[test]
    fn a_whose_has_the_id_its_keys_are_made_of_and_the_fields_of_its_requests() {
        let bot = Which::Bot("b1".into());
        assert_eq!(bot.id(), "bot:b1");
        assert_eq!(
            bot.about("a.md", &[("version", "v1")]),
            json!({"bot": "b1", "name": "a.md", "version": "v1"})
        );
        let project = which_of("project:p1");
        assert_eq!(project, Which::Project("p1".into()));
        assert_eq!(project.fields(), json!({"projectId": "p1"}));
    }

    #[test]
    fn filter_matches_name_or_preview_case_insensitively() {
        assert!(matches_filter("layout.md", "Layout", ""));
        assert!(matches_filter("layout.md", "Layout", "   "));
        assert!(matches_filter("firmware-layout.md", "Layout", "FIRMWARE"));
        assert!(matches_filter("update-check.md", "Update check", "check"));
        assert!(!matches_filter(
            "update-check.md",
            "Update check",
            "missing"
        ));
    }

    #[test]
    fn forget_summary_handles_singular_and_plural_counts() {
        assert_eq!(
            forget_summary(&["a.md".into()], 1, false),
            "Would remove 1 note and redact 1 transcript entry."
        );
        assert_eq!(
            forget_summary(&["a.md".into(), "b.md".into()], 3, true),
            "Removed 2 notes and redacted 3 transcript entries."
        );
    }

    #[test]
    fn search_memory_fields_builds_bot_project_and_global_queries() {
        assert_eq!(
            search_memory_fields("  orchard ", Some("b1"), None, 50).unwrap(),
            json!({"text": "orchard", "bot": "b1", "limit": 50})
        );
        assert_eq!(
            search_memory_fields("pruning", None, Some("p1"), 25).unwrap(),
            json!({"text": "pruning", "projectId": "p1", "limit": 25})
        );
        assert_eq!(
            search_memory_fields("frost", None, None, 500).unwrap(),
            json!({"text": "frost", "limit": 200})
        );
        assert!(search_memory_fields("   ", Some("b1"), None, 50).is_err());
        assert!(search_memory_fields("ok", Some("b1"), Some("p1"), 50).is_err());
    }
}
