//! Backup (`make_backup`, `check_backup`, `restore_backup`, `undo_restore`): one locked file with all there is, and
//! back. Each way has a sheet of its own. The passwords are in no form: they are wiped when a
//! sheet shuts, when Settings is left and when the window ends.

use crate::addons::{counted, size_text};
use crate::app::App;
use crate::controls;
use crate::dialog::{self, Ask};
use crate::forms::{self, Kind};
use crate::routines::labelled;
use crate::settings::{RESTORED, Section, problem, run_key, run_problem, small};
use crate::times;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use weft::{Align, Cx, El, OpenOptions, col, row};

type V = El<App>;

/// The panel for the folder a backup goes to, and the one for the file that comes back.
pub const FOLDER_PANEL: &str = "backup-folder";
pub const FILE_PANEL: &str = "backup-file";

/// Least of a password, in characters, as the service has it.
const MIN_PASSWORD: usize = 8;
const PASSWORD: &str = "settings-backup-password";

/// What the person is doing with a backup.
#[derive(Default)]
pub struct Backup {
    open: Option<Open>,
    password: String,
    again: String,
    /// Which sheet it is, counted: what is said of the file of one is not said in the next.
    serial: u64,
}

enum Open {
    Make,
    Restore(PathBuf),
    Back,
}

impl Backup {
    /// Shuts the sheet; no password stays.
    pub fn shut(&mut self) {
        self.open = None;
        forms::wipe_string(&mut self.password);
        forms::wipe_string(&mut self.again);
    }
}

/// No password is ever written out.
impl std::fmt::Debug for Backup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backup").finish_non_exhaustive()
    }
}

impl Drop for Backup {
    fn drop(&mut self) {
        self.shut();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Made {
    path: String,
    bytes: u64,
    bots: usize,
    conversations: usize,
    left_out: usize,
    left_out_names: Vec<String>,
}

#[derive(Deserialize)]
struct About {
    id: String,
    at: i64,
    bots: usize,
    conversations: usize,
}

/// How the last restore went (`get_restored`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Restored {
    at: i64,
    made: i64,
    /// Where what was here before is, while it is there.
    #[serde(default)]
    aside: Option<String>,
    #[serde(default)]
    failed: String,
    /// What has to be given its key again.
    #[serde(default)]
    again: Vec<String>,
    /// It was a way back, and `made` is when what came back was put aside.
    #[serde(default)]
    went_back: bool,
    /// What is aside is what a backup brought, not what was here before it.
    #[serde(default)]
    aside_restored: Option<bool>,
}

fn make_key() -> String {
    run_key("backup-make")
}

fn check_key(app: &App) -> String {
    run_key(&format!("backup-check:{}", app.settings.backup.serial))
}

fn restore_key() -> String {
    run_key("backup-restore")
}

fn back_key() -> String {
    run_key("backup-back")
}

/// `3 bots and 12 chats`.
fn holds(bots: usize, conversations: usize) -> String {
    format!(
        "{} and {}",
        counted(bots, "bot", "bots"),
        counted(conversations, "chat", "chats")
    )
}

// ---- What is done ----

fn begin(app: &mut App, open: Open) {
    app.settings.backup.shut();
    for key in [make_key(), restore_key(), back_key()] {
        app.state.pages.saves.clear(&key);
        // What went in the last sheet is no reason to shut this one.
        app.state.pages.saves.edit(&key);
    }
    app.settings.backup.serial += 1;
    app.settings.backup.open = Some(open);
}

/// Shuts the sheet, unless what it asked for is on its way: the answer would come to nobody.
fn dismiss(app: &mut App) {
    let saves = &app.state.pages.saves;
    if ![make_key(), restore_key(), back_key()]
        .iter()
        .any(|key| saves.busy(key))
    {
        app.settings.backup.shut();
    }
}

/// What an answer changes in the sheets.
pub fn after_lines(app: &mut App) {
    let saves = &app.state.pages.saves;
    let done = match app.settings.backup.open {
        Some(Open::Make) => saves.saved(&make_key()),
        Some(Open::Restore(_)) => saves.saved(&restore_key()),
        Some(Open::Back) => saves.saved(&back_key()),
        None => false,
    };
    if done {
        app.settings.backup.shut();
    }
}

/// A folder or a file was picked in a panel.
pub fn chosen(app: &mut App, tag: &str, path: &Path) {
    if tag == FILE_PANEL {
        return begin(app, Open::Restore(path.to_owned()));
    }
    let backup = &app.settings.backup;
    if matches!(backup.open, Some(Open::Make)) && ready(backup) {
        let fields = json!({"folder": path.to_string_lossy(), "password": backup.password});
        app.run(&make_key(), "make_backup", fields, &[]);
    }
}

/// Whether the new password may be used.
fn ready(backup: &Backup) -> bool {
    backup.password.chars().count() >= MIN_PASSWORD && backup.password == backup.again
}

/// Opens the file with the password, to show what it holds.
fn check(app: &mut App) {
    let key = check_key(app);
    let backup = &app.settings.backup;
    if let Some(Open::Restore(path)) = &backup.open
        && !backup.password.is_empty()
        && !app.state.pages.saves.busy(&key)
    {
        let fields = json!({"path": path.to_string_lossy(), "password": backup.password});
        app.run(&key, "check_backup", fields, &[]);
    }
}

/// What the file holds, once the service has opened it.
fn checked(app: &App) -> Option<About> {
    let (key, saves) = (check_key(app), &app.state.pages.saves);
    if saves.busy(&key) || saves.error(&key).is_some() {
        return None;
    }
    serde_json::from_value(saves.output(&key)?.clone()).ok()
}

fn restore(app: &mut App) {
    let backup = &app.settings.backup;
    if let (Some(Open::Restore(path)), Some(about)) = (&backup.open, checked(app))
        && !app.state.pages.saves.busy(&restore_key())
    {
        let fields = json!({
            "path": path.to_string_lossy(), "password": backup.password, "backup": about.id,
        });
        app.run(&restore_key(), "restore_backup", fields, &[RESTORED]);
    }
}

// ---- Drawing ----

/// A day as it is written inside a sentence.
fn within(day: String) -> String {
    match day.starts_with("Today") || day.starts_with("Yesterday") {
        true => day.to_lowercase(),
        false => day,
    }
}

pub fn group(app: &App, k: &Tokens) -> V {
    let saves = &app.state.pages.saves;
    let mut rows = vec![forms::setting(
        k,
        "Back up everything",
        Some("Your bots, chats, notes, routines, projects and their files, in one locked file."),
        small(k, "settings-backup", "Back up…", Kind::Fill, true).on_press_with(
            |app: &mut App, act| {
                begin(app, Open::Make);
                act.focus(PASSWORD);
            },
        ),
    )];
    // The sheet says it while it is open.
    if app.settings.backup.open.is_none() {
        rows.extend(run_problem(app, k, &make_key()));
    }
    let made = (saves.output(&make_key())).and_then(|v| Made::deserialize(v).ok());
    if let Some(made) = made {
        let about = format!(
            "Saved to {}: {}, {}.",
            made.path,
            holds(made.bots, made.conversations),
            size_text(made.bytes)
        );
        rows.push(
            forms::note(k, &about)
                .key("settings-backup-made")
                .pad_xy(0.0, SPACE_2),
        );
        if made.left_out > 0 {
            let more = match made.left_out - made.left_out_names.len().min(made.left_out) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            let why = format!(
                "{} could not be read and {} not in it: {}{more}.",
                counted(made.left_out, "file", "files"),
                if made.left_out == 1 { "is" } else { "are" },
                made.left_out_names.join(", "),
            );
            rows.push(problem(k, &why));
        }
    }
    rows.push(forms::setting(
        k,
        "Restore a backup",
        Some("Puts the bots and chats of a backup in the place of those here."),
        small(k, "settings-restore", "Restore…", Kind::Fill, true).on_press_with(|_, act| {
            act.open_panel(FILE_PANEL, OpenOptions::new().title("Choose a backup"))
        }),
    ));
    if let Some(last) = app.state.pages.value::<Restored>(RESTORED) {
        let day = |at| times::day_time(&app.zone, at, app.now);
        let (at, made) = (day(last.at), within(day(last.made)));
        let what = match (last.failed.as_str(), last.went_back) {
            ("", false) => format!("{at}: the backup made {made} was restored."),
            ("", true) => {
                format!("{at}: what was put aside {made} is here again.")
            }
            (why, false) => format!(
                "{at}: the backup made {made} was not restored, and everything is as it was: {why}"
            ),
            (why, true) => format!(
                "{at}: what was put aside {made} could not be brought back, and everything is as it was: {why}"
            ),
        };
        rows.push(match last.failed.is_empty() {
            true => forms::note(k, &what)
                .key("settings-restored")
                .pad_xy(0.0, SPACE_2),
            false => problem(k, &what),
        });
        if !last.again.is_empty() {
            let list = last.again.join(", ");
            rows.push(forms::note(
                k,
                &format!("These do not work yet: {list}. Give their key, or sign in again."),
            ));
        }
        if let Some(aside) = &last.aside {
            let (name, hint) = match last.aside_restored == Some(true) {
                true => ("Go back to the restored data", "The data of the backup"),
                false => ("Go back to before the restore", "What was here before"),
            };
            rows.push(forms::setting(
                k,
                name,
                Some(&format!(
                    "{hint} is in {aside}. Delete that folder when you do not need it."
                )),
                small(k, "settings-go-back", "Go back…", Kind::Fill, true)
                    .on_press(|app: &mut App| begin(app, Open::Back)),
            ));
        }
    }
    forms::group(k, Section::Backup.id(), Section::Backup.title(), rows)
}

pub fn sheet(app: &App, cx: &Cx, k: &Tokens) -> Option<[V; 2]> {
    let ask = match app.settings.backup.open.as_ref()? {
        Open::Make => making(app, cx, k),
        Open::Restore(path) => restoring(app, cx, k, path),
        Open::Back => going_back(app, k),
    };
    Some(dialog::dialog(k, cx, ask, dismiss))
}

fn actions(k: &Tokens, go: V) -> V {
    let cancel = controls::action(
        k,
        "settings-backup-cancel",
        "Cancel",
        Kind::Ghost,
        false,
        true,
    )
    .on_press(dismiss);
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(cancel)
        .child(go)
}

fn password(app: &App, k: &Tokens) -> forms::Field {
    forms::secret_field(
        k,
        PASSWORD,
        "Password",
        &app.settings.backup.password,
        |app: &mut App, _, new| {
            let key = check_key(app);
            app.state.pages.saves.clear(&key);
            let held = &mut app.settings.backup.password;
            forms::wipe_string(held);
            held.push_str(new);
        },
    )
}

fn making(app: &App, cx: &Cx, k: &Tokens) -> Ask {
    let (backup, saves) = (&app.settings.backup, &app.state.pages.saves);
    let busy = saves.busy(&make_key());
    let again = forms::secret_field(
        k,
        "settings-backup-again",
        "The same password again",
        &backup.again,
        |app: &mut App, _, new| {
            let held = &mut app.settings.backup.again;
            forms::wipe_string(held);
            held.push_str(new);
        },
    );
    let short = !backup.password.is_empty() && backup.password.chars().count() < MIN_PASSWORD;
    // Not while the second is still being typed.
    let other = !backup.password.starts_with(&backup.again);
    let says = match (short, other) {
        (_, true) => forms::error(k, "The two passwords are not the same."),
        (true, _) => forms::note(k, "At least 8 characters.").pad_xy(0.0, 0.0),
        _ => forms::note(
            k,
            "Nobody can open the file without the password, and Bate cannot find it again for you.",
        )
        .pad_xy(0.0, 0.0),
    };
    let body = col()
        .gap(SPACE_3)
        .child(forms::paragraph(
            k,
            "Left out: the keys and sign-ins that Bate keeps, browser profiles, paired devices, logs, recordings no bot was given yet, and how the window looks. So are folders outside Bate that a bot works in. A sign-in that a program keeps in a bot's own folder is in the file.",
        ))
        .child(labelled(
            k,
            "Password",
            password(app, k).disabled(busy).build(cx).w_full(),
        ))
        .child(labelled(
            k,
            "The same password again",
            again.disabled(busy).build(cx).w_full(),
        ))
        .child(says);
    let go = "settings-backup-go";
    let go = match busy {
        true => controls::busy(k, go, "Backing up", false),
        false => controls::action(
            k,
            go,
            "Choose a folder…",
            Kind::Primary,
            false,
            ready(backup),
        )
        .on_press_with(|_: &mut App, act| {
            act.open_panel(
                FOLDER_PANEL,
                OpenOptions::new()
                    .directories(true)
                    .title("Where the backup goes"),
            )
        }),
    };
    Ask {
        key: "settings-backup-sheet".to_owned(),
        title: "Back up everything".to_owned(),
        body,
        error: forms::failure(app, k, &make_key()),
        actions: actions(k, go),
        focus: Some(PASSWORD.to_owned()),
    }
}

fn going_back(app: &App, k: &Tokens) -> Ask {
    let busy = app.state.pages.saves.busy(&back_key());
    let line = |text: &str| controls::words(text, SIZE_UI, LEADING, k.fg);
    let key = "settings-go-back-go";
    let go = match busy {
        true => controls::busy(k, key, "Going back", false),
        false => controls::action(k, key, "Go back", Kind::Primary, false, true)
            .on_press(|app: &mut App| app.run(&back_key(), "undo_restore", json!({}), &[RESTORED])),
    };
    Ask {
        key: "settings-go-back-sheet".to_owned(),
        title: "Go back".to_owned(),
        body: col().gap(SPACE_3).child(line(
            "What is in that folder comes back, and what is here now is put aside in its turn, with all that was done since. Nothing is deleted. Bate restarts.",
        )).child(line(
            "Keys and sign-ins you changed since then stay as they are now. Something a bot had planned for later may be done a second time.",
        )),
        error: forms::failure(app, k, &back_key()),
        actions: actions(k, go),
        focus: Some(key.to_owned()),
    }
}

fn restoring(app: &App, cx: &Cx, k: &Tokens, path: &Path) -> Ask {
    let saves = &app.state.pages.saves;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let about = checked(app);
    let (checking, busy) = (saves.busy(&check_key(app)), saves.busy(&restore_key()));
    let line = |text: &str| controls::words(text, SIZE_UI, LEADING, k.fg);
    let mut file = col().gap(SPACE_1).child(line(&name));
    let mut rest = Vec::new();
    let key = "settings-restore-go";
    let go = match &about {
        None => {
            rest.push(labelled(
                k,
                "Password",
                password(app, k)
                    .disabled(checking)
                    .on_submit(|app: &mut App, _| check(app))
                    .build(cx)
                    .w_full(),
            ));
            let typed = !app.settings.backup.password.is_empty();
            match checking {
                true => controls::busy(k, key, "Opening", false),
                false => {
                    controls::action(k, key, "Open", Kind::Primary, false, typed).on_press(check)
                }
            }
        }
        Some(about) => {
            let made = format!(
                "Made {}: {}.",
                within(times::day_time(&app.zone, about.at, app.now)),
                holds(about.bots, about.conversations)
            );
            file = file.child(line(&made));
            rest.push(line(
                "Restore only a backup you made: its bots come with all they were allowed, and with the programs they start.",
            ));
            rest.push(line(
                "They take the place of everything here. What is here now is not deleted: it is put aside in a folder, and you can go back to it.",
            ));
            rest.push(line(
                "All bots come back paused. On another Mac their keys and sign-ins have to be given again. Bate restarts.",
            ));
            match busy {
                true => controls::busy(k, key, "Restoring", false),
                false => {
                    controls::action(k, key, "Restore", Kind::Danger, false, true).on_press(restore)
                }
            }
        }
    };
    let why = if about.is_some() {
        restore_key()
    } else {
        check_key(app)
    };
    Ask {
        key: "settings-restore-sheet".to_owned(),
        title: "Restore a backup".to_owned(),
        body: col().gap(SPACE_3).child(file).children(rest),
        error: forms::failure(app, k, &why),
        actions: actions(k, go),
        focus: about.is_none().then(|| PASSWORD.to_owned()),
    }
}
