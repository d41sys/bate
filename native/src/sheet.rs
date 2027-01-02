//! The one sheet for installing, adding to more bots and removing an add-on: what it is, who made
//! it, what it may do and who gets it (`Sheet.tsx`).
//!
//! The page's sheet is a modal dialog: here an `overlay()` the size of the window, in the scrim's
//! colour, with the raised card in its middle. weft keeps the focus in it, and Esc, Cancel and a
//! press on the scrim close it. What it shows is made again at each frame by the page that opened
//! it (an `Ask`); what is ticked, the failure of the last try and the steps that are being taken
//! are kept here.
//!
//! Going is a list of steps, each a request (`Step`) for one of the ticked ids, taken one after
//! the other so that one failure does not stop the others. When none failed the sheet closes;
//! else it stays with the ones that failed ticked, so that a second try repeats only those.

use crate::addons::{self, Flow, by_line};
use crate::app::App;
use crate::controls::words;
use crate::icons::{Glyph, sign};
use crate::state::Bot;
use crate::tokens::*;
use crate::view::avatar;
use crate::{connectors, plugins, skills, workplaces};
use serde_json::Value;
use std::collections::VecDeque;
use weft::{Align, Cx, El, Role, Scheme, col, el, rich, row, span};

type V = El<App>;

/// What opened the sheet: each page says what its sheet shows.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // one is open at a time
pub enum Ask {
    Connector(connectors::Ask),
    Skill(skills::Ask),
    Workplace(workplaces::Ask),
    Bundle(plugins::Ask),
}

/// Who or what an add-on goes to, or is taken from: a bot, or a project.
pub struct Who {
    pub legend: &'static str,
    pub items: Vec<Item>,
    /// Ticked when the sheet opens.
    pub ticked: Vec<String>,
    /// Nothing ticked is allowed.
    pub optional: bool,
}

pub struct Item {
    pub id: String,
    pub bot: Option<Bot>,
    pub label: String,
    pub note: Option<String>,
    /// It cannot be ticked.
    pub off: bool,
}

/// A request to make for one of the ticked ids (`who`), or, with no id, one that must go first
/// and that every other waits for (an install).
pub struct Step {
    pub who: String,
    /// What it is about, when one id has several: said with its error.
    pub what: Option<String>,
    pub command: &'static str,
    pub fields: Value,
    /// The resources to read again when it went.
    pub then: Vec<String>,
}

/// The steps of a try for the ids ticked: whether a step that is not for one of them (an install) was
/// done already is the second argument.
pub type Steps = Box<dyn Fn(&[String], bool) -> Vec<Step>>;

/// Everything the sheet shows and does, as its page says it now.
pub struct Content {
    pub title: String,
    pub about: Option<String>,
    pub maker: Option<String>,
    /// What the add-on's own file says about who made it: shown as a claim.
    pub author: Option<String>,
    pub facts: Vec<String>,
    pub may: Vec<String>,
    /// What the person agrees to before anything is fetched.
    pub agree: Option<String>,
    /// Fields the sheet has of its own (a new connector's), each with the margins over and under it.
    pub fields: Vec<(f32, f32, V)>,
    pub who: Option<Who>,
    pub action: String,
    pub danger: bool,
    /// What is happening while it runs (a download's progress).
    pub status: Option<String>,
    /// Why it cannot be done: shown, and the action is off.
    pub blocked: Option<String>,
    /// The fields the sheet has of its own are filled in as they must be.
    pub ready: bool,
    /// The steps for the ticked ids; the flag is whether a step with no id went already.
    pub steps: Steps,
}

/// The sheet that is open.
#[derive(Debug)]
pub struct Open {
    pub ask: Ask,
    pub ticked: Vec<String>,
    /// Why the last try failed, one line for each that did.
    pub error: String,
    job: Option<Job>,
    /// A step with no id went: a second try does not do it again.
    prepared: bool,
}

#[derive(Debug)]
struct Job {
    queue: VecDeque<StepAsk>,
    /// The key of the request that is out, the id it is for and what it is about.
    current: Option<(String, String, Option<String>)>,
    failed: Vec<(String, String)>,
}

#[derive(Debug)]
struct StepAsk {
    who: String,
    what: Option<String>,
    command: &'static str,
    fields: Value,
    then: Vec<String>,
}

/// What the sheet of `ask` shows now; none when what it is about is gone.
fn content(app: &App, ui: &Cx, ask: &Ask, k: &Tokens) -> Option<Content> {
    match ask {
        Ask::Connector(a) => connectors::sheet(app, ui, k, a),
        Ask::Skill(a) => skills::sheet(ui, app, k, a),
        Ask::Workplace(a) => workplaces::sheet(app, k, a),
        Ask::Bundle(a) => plugins::sheet(app, a),
    }
}

/// What the sheet does, not how it looks: its fields are made in any colours.
fn doing(app: &App, ask: &Ask) -> Option<Content> {
    let theme = crate::tokens::theme(Scheme::Light);
    content(
        app,
        &Cx::new(&theme, (0.0, 0.0), 1.0, false),
        ask,
        &Tokens::of(Scheme::Light),
    )
}

/// Opens the sheet of `ask` over the page.
pub fn open(app: &mut App, ask: Ask) {
    // What was asked to be looked at is shown in a sheet of its own, not in the place of this one.
    skills::stop_looking(app);
    workplaces::stop_looking(app);
    let ticked = doing(app, &ask)
        .and_then(|c| c.who)
        .map(|w| w.ticked)
        .unwrap_or_default();
    app.state.pages.progress = None;
    app.addons.sheet = Some(Open {
        ask,
        ticked,
        error: String::new(),
        job: None,
        prepared: false,
    });
}

/// The sheet is closed (Cancel, Esc, a press on the scrim, or it is done). True when there was one.
pub fn close(app: &mut App) -> bool {
    crate::forms::wipe_string(&mut app.connectors.token);
    crate::skill_link::forget(app);
    let was = app.addons.sheet.take();
    if let Some(Ask::Skill(skills::Ask::Draft { .. })) = was.as_ref().map(|open| &open.ask) {
        crate::skill_draft::closed(app);
    }
    was.is_some()
}

/// A sheet whose add-on was removed elsewhere is closed: it would show nothing and still be in the
/// way of every key. A skill's always has something to show, which may be many files.
pub fn close_when_gone(app: &mut App) {
    let gone = (app.addons.sheet.as_ref())
        .filter(|open| open.job.is_none() && !matches!(open.ask, Ask::Skill(_)))
        .is_some_and(|open| doing(app, &open.ask).is_none());
    if gone {
        close(app);
    }
}

/// The page of Add-ons is left, and the sheet over it with it. What a bot was shown to do stays:
/// it is had once, and its sheet needs nothing of the page.
pub fn leave(app: &mut App) {
    let kept = matches!(
        app.addons.sheet.as_ref().map(|open| &open.ask),
        Some(Ask::Skill(skills::Ask::Review { .. }))
    );
    if !kept {
        close(app);
    }
}

/// Whether a try is on its way.
pub fn busy(app: &App) -> bool {
    app.addons.sheet.as_ref().is_some_and(|o| o.job.is_some())
}

fn tick(app: &mut App, id: &str) {
    if let Some(open) = &mut app.addons.sheet {
        match open.ticked.iter().position(|t| t == id) {
            Some(at) => {
                open.ticked.remove(at);
            }
            None => open.ticked.push(id.to_owned()),
        }
    }
}

/// The ticked ids that are still present in `who` and enabled.
fn active_ticked(who: Option<&Who>, ticked: &[String]) -> Vec<String> {
    let Some(who) = who else {
        return Vec::new();
    };
    ticked
        .iter()
        .filter(|id| who.items.iter().any(|i| !i.off && i.id == id.as_str()))
        .cloned()
        .collect()
}

fn select_all(app: &mut App) {
    let Some(open) = &app.addons.sheet else {
        return;
    };
    let Some(who) = doing(app, &open.ask).and_then(|c| c.who) else {
        return;
    };
    let ids: Vec<String> = who
        .items
        .iter()
        .filter(|i| !i.off)
        .map(|i| i.id.clone())
        .collect();
    if let Some(open) = &mut app.addons.sheet {
        open.ticked = if !ids.is_empty() && ids.iter().all(|id| open.ticked.contains(id)) {
            Vec::new()
        } else {
            ids
        };
    }
}

/// The action is pressed: the steps for the ticked ids begin.
pub fn go(app: &mut App) {
    if crate::skill_link::go(app) {
        return;
    }
    let Some(open) = &app.addons.sheet else {
        return;
    };
    if open.job.is_some() {
        return;
    }
    let Some(c) = doing(app, &open.ask) else {
        return;
    };
    let ticked = active_ticked(c.who.as_ref(), &open.ticked);
    if !can_go(&c, &ticked) {
        return;
    }
    let steps = (c.steps)(&ticked, open.prepared);
    if steps.iter().any(|s| s.who.is_empty()) {
        app.state.pages.progress = None;
    }
    if let Some(open) = &mut app.addons.sheet {
        open.error.clear();
        open.job = Some(Job {
            queue: steps
                .into_iter()
                .map(|s| StepAsk {
                    who: s.who,
                    what: s.what,
                    command: s.command,
                    fields: s.fields,
                    then: s.then,
                })
                .collect(),
            current: None,
            failed: Vec::new(),
        });
    }
    advance(app);
}

fn can_go(c: &Content, ticked: &[String]) -> bool {
    c.blocked.is_none()
        && c.ready
        && c.who
            .as_ref()
            .is_none_or(|w| w.optional || !active_ticked(Some(w), ticked).is_empty())
}

/// Takes the sheet's job as far as it can go: a step that was answered is read, the next is sent;
/// at the end the sheet closes, or says who failed.
pub fn advance(app: &mut App) {
    loop {
        let Some(open) = &mut app.addons.sheet else {
            return;
        };
        let Some(mut job) = open.job.take() else {
            return;
        };
        if let Some((key, who, what)) = job.current.take() {
            let pages = &app.state.pages;
            if pages.saves.busy(&key) {
                job.current = Some((key, who, what));
                open.job = Some(job);
                return;
            }
            let failure = pages.saves.failure(&key).map(|f| f.message.clone());
            let lost = failure.is_none() && pages.saves.output(&key).is_none();
            match failure
                .or_else(|| lost.then(|| "the connection to the service was lost".to_owned()))
            {
                Some(why) => {
                    let why = match what {
                        Some(what) => format!("{what}: {why}"),
                        None => why,
                    };
                    job.failed.push((who.clone(), why));
                    // What must go first failed: nothing else is tried.
                    if who.is_empty() {
                        job.queue.clear();
                    }
                }
                None if who.is_empty() => {
                    open.prepared = true;
                    app.state.pages.progress = None;
                }
                None => {}
            }
        }
        let open = app.addons.sheet.as_mut().expect("the sheet is open");
        let Some(step) = job.queue.pop_front() else {
            finish(app, job.failed);
            return;
        };
        app.addons.serial += 1;
        let key = format!("addons:sheet:run:{}", app.addons.serial);
        let then: Vec<&str> = step.then.iter().map(String::as_str).collect();
        job.current = Some((key.clone(), step.who, step.what));
        open.job = Some(job);
        app.run(&key, step.command, step.fields, &then);
    }
}

/// Every step was taken: the sheet is done with, or keeps the ids that failed ticked.
fn finish(app: &mut App, failed: Vec<(String, String)>) {
    if failed.is_empty() {
        close(app);
        return;
    }
    let Some(open) = &app.addons.sheet else {
        return;
    };
    let who = doing(app, &open.ask).and_then(|c| c.who);
    let label = |id: &str| {
        who.as_ref()
            .and_then(|w| w.items.iter().find(|i| i.id == id))
            .map(|i| i.label.clone())
    };
    let error = failed
        .iter()
        .map(|(id, why)| match label(id) {
            Some(name) => format!("{name}: {why}"),
            None => why.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut again: Vec<String> = Vec::new();
    for (id, _) in failed {
        if !id.is_empty() && !again.contains(&id) {
            again.push(id);
        }
    }
    if let Some(open) = &mut app.addons.sheet {
        open.error = error;
        if who.is_some() && !again.is_empty() {
            open.ticked = again;
        }
    }
}

// ---- Drawing ----

/// The width of a sheet's panel at most, and what its title and its text are set in.
pub(crate) fn h3(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg)
        .weight(WEIGHT_STRONG)
        .role(Role::Heading)
}

fn paragraph(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg)
}

/// `.sheet ul:not(.rows)`: a list with a bullet before each line, set in `--space-4`.
fn bullets(k: &Tokens, lines: &[String]) -> V {
    let mut c = col();
    for line in lines {
        c = c.child(
            row()
                .child(
                    words("•", SIZE_UI, LEADING, k.fg)
                        .w(SPACE_4)
                        .shrink(0.0)
                        .center(),
                )
                .child(paragraph(k, line).w(0.0).grow(1.0)),
        );
    }
    c
}

/// A checkbox: a square with a tick in it, on the main colour while it is ticked, with the margins
/// of a browser's own (`3px 3px 3px 4px`).
pub(crate) fn checkbox(k: &Tokens, on: bool) -> V {
    // The mark of [`weft_kit::Checkbox`]; the row around it is what is pressed.
    let c = theme(k.scheme).colors;
    let b = el().size(16.0, 16.0).shrink(0.0).radius(4.0).center();
    let b = if on {
        b.fill(c.accent)
            .child(sign(Glyph::Check, 12.0, c.on_accent))
    } else {
        b.fill(c.raised).border(1.0, k.border_field)
    };
    row().shrink(0.0).pad(SPACE_0).child(b)
}

/// `label.row`: a checkbox, a face and a name over its small lines; one that cannot be ticked is
/// dimmed and a small line says why.
pub(crate) struct Row<'a> {
    pub key: String,
    pub name: &'a str,
    pub face: Option<V>,
    pub lines: Vec<V>,
    pub on: bool,
    pub off: bool,
}

pub(crate) fn tick_row(k: &Tokens, row: Row, press: impl Fn(&mut App) + 'static) -> V {
    let dim = |v: V| if row.off { v.opacity(0.6) } else { v };
    let many = row.lines.len() > 1;
    let name = crate::forms::named(dim(words(row.name, SIZE_UI, LEADING, k.fg)), row.lines)
        .w(0.0)
        .grow(1.0);
    // Beside more than one small line the mark stands by the name, not by the middle of them.
    let side = match many {
        true => Align::Start,
        false => Align::Center,
    };
    let b = crate::controls::button(k, row.key, row.name, row.off)
        .align(side)
        .role(Role::Checkbox)
        .checked(row.on)
        .opacity(1.0)
        .w_full()
        .min_h(ROW_H)
        .pad_xy(SPACE_2, SPACE_1)
        .gap(SPACE_2)
        .child(
            weft::row()
                .h(LEADING)
                .shrink(0.0)
                .align(Align::Center)
                .child(dim(checkbox(k, row.on))),
        )
        .children(row.face.map(dim))
        .child(name);
    if row.off {
        b
    } else {
        b.hover_fill(k.bg_hover).on_press(press)
    }
}

fn who_row(k: &Tokens, item: &Item, on: bool) -> V {
    let id = item.id.clone();
    let row = Row {
        key: format!("sheet-who-{}", item.id),
        name: &item.label,
        face: item.bot.as_ref().map(|bot| avatar(bot, AVATAR, k)),
        lines: (item.note.iter()).map(|n| addons::small(k, n)).collect(),
        on,
        off: item.off,
    };
    tick_row(k, row, move |app: &mut App| tick(app, &id))
}

/// `.sheet > form button`: the one action a form is for.
fn action_button(k: &Tokens, c: &Content, enabled: bool) -> V {
    let kind = if c.danger {
        crate::forms::Kind::Destroy
    } else {
        crate::forms::Kind::Primary
    };
    crate::forms::action(k, "sheet-go", &c.action, kind, false, enabled).on_press(go)
}

fn small_button(k: &Tokens, key: &str, label: &str, on_press: impl Fn(&mut App) + 'static) -> V {
    crate::forms::action(k, key, label, crate::forms::Kind::Fill, true, true).on_press(on_press)
}

/// The sheet over the page: a scrim that closes it, and the raised panel.
pub fn view(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(open) = &app.addons.sheet else {
        return Vec::new();
    };
    let Some(mut c) = content(app, cx, &open.ask, k) else {
        return Vec::new();
    };
    let running = open.job.is_some();
    let ticked = &open.ticked;

    let mut flow = Flow::new();
    if let Some(about) = &c.about {
        flow.p(paragraph(k, about));
    }
    for (top, bottom, field) in std::mem::take(&mut c.fields) {
        flow.push(top, bottom, field);
    }
    if c.maker.is_some() || c.author.is_some() {
        flow.push(SPACE_3, SPACE_1, h3(k, "Made by"));
        if let Some(maker) = &c.maker {
            flow.p(paragraph(k, maker));
        }
        if let Some(author) = &c.author {
            flow.p(paragraph(k, &by_line(author)));
        }
    }
    for (title, lines) in [("What it is", &c.facts), ("What it may do", &c.may)] {
        if !lines.is_empty() {
            flow.push(SPACE_3, SPACE_1, h3(k, title));
            flow.push(SPACE_1, SPACE_1, bullets(k, lines));
        }
    }
    if let Some(agree) = &c.agree {
        flow.p(rich([
            span(format!("{agree} ")),
            span("Nothing is downloaded until you agree.").weight(WEIGHT_STRONG),
        ])
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg));
    }
    if let Some(who) = &c.who {
        let mut set = col()
            .child(words(who.legend, SIZE_SMALL, LEADING_SMALL, k.fg_muted).role(Role::Heading));
        // The sides are for the ring of a focused row, which the scrolling body would cut.
        let mut list = col().gap(SPACE_1).pad_xy(SPACE_0, SPACE_2);
        if who.items.is_empty() {
            list = list.child(addons::note(k, "None yet."));
        }
        for item in &who.items {
            list = list.child(who_row(k, item, !item.off && ticked.contains(&item.id)));
        }
        set = set.child(list);
        let ids: Vec<&str> = who
            .items
            .iter()
            .filter(|i| !i.off)
            .map(|i| i.id.as_str())
            .collect();
        if ids.len() > 1 {
            let all = ids
                .iter()
                .all(|id| ticked.iter().any(|t| t.as_str() == *id));
            set = set.child(row().child(small_button(
                k,
                "sheet-all",
                if all { "Select none" } else { "Select all" },
                select_all,
            )));
        }
        flow.push(SPACE_3, SPACE_3, set.role(Role::Group).label(who.legend));
    }
    if let Some(status) = &c.status {
        flow.p(addons::note(k, status)
            .role(Role::Status)
            .key("sheet-status"));
    }
    if let Some(why) = &c.blocked {
        flow.p(addons::error_line(k, why).key("sheet-blocked"));
    }
    let error =
        (!open.error.is_empty()).then(|| addons::error_line(k, &open.error).key("sheet-error"));

    let enabled = !running && can_go(&c, ticked);
    let actions = row()
        .key("sheet-actions")
        .shrink(0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            crate::forms::action(
                k,
                "sheet-cancel",
                "Cancel",
                crate::forms::Kind::Ghost,
                false,
                true,
            )
            .on_press(|app: &mut App| {
                close(app);
            }),
        )
        .child(action_button(k, &c, enabled));
    let ask = crate::dialog::Ask {
        key: "sheet-panel".to_owned(),
        title: c.title.clone(),
        body: flow.col(),
        error,
        actions,
        focus: None,
    };
    crate::dialog::dialog(k, cx, ask, |app| {
        // A recorded draft cannot be had again, and one of a chat costs: only Cancel throws it away.
        let kept = match app.addons.sheet.as_ref().map(|open| &open.ask) {
            Some(Ask::Skill(skills::Ask::Review { .. })) => true,
            Some(Ask::Skill(skills::Ask::Draft { .. })) => {
                matches!(app.skill_draft, crate::skill_draft::Draft::Here)
            }
            _ => false,
        };
        if !kept {
            close(app);
        }
    })
    .into()
}
