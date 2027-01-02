//! Starts a routine when a file is added to its folder (PROTOCOL.md, "When a file is added to a
//! folder"). The disk is only asked on threads of their own: a folder on a network volume may not
//! answer for minutes. Each routine has one look out at a time, which takes what is remembered of
//! the folder with it and brings it back.

use super::*;
use crate::limit::Reach;
use proto::dir::real_path;
use proto::routines::Folder;
use std::os::unix::fs::MetadataExt;
use std::sync::{LazyLock, mpsc};

/// A folder with more entries than this is not looked through.
const MOST_ENTRIES: usize = 100_000;
/// The files of one run that are named; the others are counted.
const NAMED: usize = 50;
/// How long files that are ready wait for others that still arrive.
const GATHER: Duration = Duration::from_secs(60);
/// A look that is out for longer says that the folder does not answer.
const HANG_MS: u64 = 30_000;
/// While a rule holds the routine, only every so many looks is one made.
const HELD_LOOKS: u64 = 6;
/// The same for a folder being saved. macOS may ask the person about it meanwhile.
const SAVE_WAIT: Duration = Duration::from_secs(60);
/// A change Bate kept a copy for is looked for this far before the last look: the copy is stored
/// before the file is written.
const WRITTEN_MARGIN_MS: u64 = 60_000;
const NO_ANSWER: &str = "The folder does not answer.";

/// How files that are not finished end.
const UNFINISHED: [&str; 10] = [
    "crdownload",
    "download",
    "part",
    "partial",
    "opdownload",
    "filepart",
    "aria2",
    "icloud",
    "tmp",
    "temp",
];

/// A time in milliseconds that a test may set.
fn setting(name: &str, default: u64) -> u64 {
    (std::env::var(name).ok())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// How often a folder is looked at.
static EVERY_MS: LazyLock<u64> = LazyLock::new(|| setting("APPD_FOLDER_EVERY_MS", 10_000));
/// How long a file must stay as it is to count as arrived.
static SETTLE_MS: LazyLock<u64> = LazyLock::new(|| setting("APPD_FOLDER_SETTLE_MS", 5_000));

type Key = (String, String);

/// What the core keeps of the folders that start routines.
#[derive(Default)]
pub(super) struct Folders {
    /// When the next look is due; 0 forces a recheck.
    pub(super) due: u64,
    watched: HashMap<Key, Watched>,
    /// The folder a `set_routine` being handled may set: it was looked at for this bot.
    checked: Option<(String, Folder)>,
}

#[derive(Default)]
struct Watched {
    /// None while a look has it, and before the first.
    memory: Option<Memory>,
    out: Option<Out>,
    due: u64,
    /// The routine's own run was at work since the last look began.
    own_run: bool,
}

/// A look that is out.
struct Out {
    number: u64,
    since: u64,
    own_run: bool,
}

/// What a look leaves for the next one.
#[derive(Default)]
pub struct Memory {
    /// None until the first look, which only takes in what is there.
    seen: Option<Seen>,
    /// New files that did not start a run yet, by name.
    waiting: HashMap<String, Waiting>,
    /// When the folder's own entry last changed as it was last listed: with the same time again
    /// there is no new name in it.
    listed: Option<(i64, i64)>,
    /// When the last look began.
    at: u64,
}

struct Seen {
    /// Which folder it is: another one of the same path is looked at anew.
    folder: i64,
    /// The names in it that start nothing any more, each as `name_key`.
    names: HashSet<u64>,
}

struct Waiting {
    /// Size and times, as last seen.
    stamp: Option<(u64, [i64; 4])>,
    /// Since when it is as it is.
    since: Instant,
}

/// What the person lets the bot read, and whether it may read the folder without asking.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    reach: Reach,
    alone: bool,
}

impl Access {
    /// The real path of `folder`, if it is a folder the bot may read.
    fn folder(&self, folder: &Path) -> Result<PathBuf, String> {
        let real = real_path(folder).map_err(|e| unreadable(&e))?;
        if !real.is_dir() {
            return Err("There is no folder there, but something else.".into());
        }
        self.reach.reads(&real)?;
        if !self.alone {
            return Err("This bot may not read files without asking you. First allow that in the bot's settings, under What the bot may do.".into());
        }
        Ok(real)
    }
}

fn unreadable(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "The folder is not there.".into(),
        io::ErrorKind::PermissionDenied => "macOS does not let Bate read that folder.".into(),
        _ => format!("The folder cannot be read: {e}."),
    }
}

/// What a look needs to know besides what it remembers.
struct Ask {
    folder: Folder,
    access: Access,
    /// The files there that Bate itself wrote of late.
    written: HashSet<String>,
    own_run: bool,
}

#[derive(Default)]
pub struct Looked {
    /// The names of the files to start a run with.
    ready: Vec<String>,
    /// The names this look is the first to see.
    fresh: Vec<String>,
    /// Some file is still being written.
    arriving: bool,
    /// What was seen is not what is stored.
    changed: bool,
}

/// A folder start's path and ending, checked as far as the disk is not needed.
pub(super) fn clean_folder(f: &mut Folder) -> Result<(), String> {
    if !f.path.starts_with('/') || f.path.len() > 1024 || f.path.chars().any(char::is_control) {
        return Err("`folder.path` must be the full path of a folder".into());
    }
    let ending = f.ending.take().unwrap_or_default();
    let ending = ending.trim();
    let ending = ending.strip_prefix('.').unwrap_or(ending).to_lowercase();
    if ending.is_empty() {
        return Ok(());
    }
    let odd = |c: char| c == '/' || c.is_whitespace() || unseen(c);
    if ending.chars().count() > 20 || ending.chars().any(odd) {
        return Err("The ending must be a short one, as in `pdf`.".into());
    }
    if UNFINISHED.contains(&ending.as_str()) {
        return Err(format!(
            "Files that end in .{ending} are not finished, so they start nothing."
        ));
    }
    f.ending = Some(ending);
    Ok(())
}

/// Whether a file of this name can start a run.
fn counts(name: &str, ending: Option<&str>) -> bool {
    let lower = name.to_lowercase();
    let ends = |with: &str| {
        lower
            .strip_suffix(with)
            .is_some_and(|rest| rest.ends_with('.'))
    };
    // `.sb-`: how macOS names a file while an app replaces it.
    let unfinished = name.starts_with('.')
        || name.starts_with("~$")
        || name.ends_with('~')
        || lower.contains(".sb-")
        || UNFINISHED.iter().any(|with| ends(with));
    !unfinished && ending.is_none_or(ends)
}

/// Eight bytes that stand for a name among those of one folder.
fn name_key(name: &str) -> u64 {
    let sum = digest::digest(&digest::SHA256, name.as_bytes());
    u64::from_le_bytes(sum.as_ref()[..8].try_into().expect("eight bytes"))
}

fn in_folder(folder: &Folder, name: &str) -> String {
    format!("{}/{name}", folder.path.trim_end_matches('/'))
}

fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}')
        || proto::reveal::has_hidden([&*c.encode_utf8(&mut [0; 4])])
}

/// `path` on one line. One with a character that breaks the line or that nobody can see is
/// written as a JSON string, with that character as its number.
fn shown(path: &str) -> String {
    if !path.chars().any(unseen) {
        return path.to_owned();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        if unseen(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            if matches!(c, '"' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out.push('"');
    out
}

/// What the bot is told of the new files `names`.
fn told(folder: &Folder, names: &[String]) -> String {
    let mut text = match names.len() {
        1 => "A new file:".to_owned(),
        n => format!("{n} new files:"),
    };
    for name in names.iter().take(NAMED) {
        text.push('\n');
        text.push_str(&shown(&in_folder(folder, name)));
    }
    if names.len() > NAMED {
        text.push_str(&format!(
            "\nand {} more in {}",
            names.len() - NAMED,
            shown(&folder.path)
        ));
    }
    text
}

/// One look at the folder: what is new in it, and whether that has arrived. An error says why it
/// cannot be looked at.
fn look(memory: &mut Memory, ask: &Ask) -> Result<Looked, String> {
    let path = Path::new(&ask.folder.path);
    let real = ask.access.folder(path)?;
    // The path as saved had no link in it: one put there since leads elsewhere.
    if real != path {
        return Err("Something else is in the folder's place.".into());
    }
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(&e))?;
    let (id, modified) = (meta.ino() as i64, (meta.mtime(), meta.mtime_nsec()));
    if memory.seen.as_ref().is_some_and(|seen| seen.folder != id) {
        *memory = Memory::default();
    }
    let mut looked = Looked::default();
    let bots = |name: &str| ask.written.contains(&in_folder(&ask.folder, name));
    if memory.seen.is_none() || memory.listed != Some(modified) {
        // Files of the routine's own run that a program it ran made cannot be told from others.
        let own = ask.own_run && ask.access.reach.writes(path);
        let mut here = HashSet::new();
        let mut names = Vec::new();
        for (n, entry) in fs::read_dir(path).map_err(|e| unreadable(&e))?.enumerate() {
            if n >= MOST_ENTRIES {
                return Err("The folder holds more than 100,000 files.".into());
            }
            let entry = entry.map_err(|e| unreadable(&e))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // A link is not followed: it may lead where the bot may not read.
            if !counts(&name, ask.folder.ending.as_deref())
                || !entry.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            let key = name_key(&name);
            here.insert(key);
            if (memory.seen.as_ref()).is_some_and(|seen| !seen.names.contains(&key)) {
                names.push((key, name));
            }
        }
        match &mut memory.seen {
            None => {
                memory.seen = Some(Seen {
                    folder: id,
                    names: here,
                });
                looked.changed = true;
            }
            Some(seen) => {
                let before = seen.names.len();
                seen.names.retain(|key| here.contains(key));
                looked.changed = seen.names.len() != before;
                let mut waited = std::mem::take(&mut memory.waiting);
                for (key, name) in names {
                    let waiting = waited.remove(&name);
                    if waiting.is_none() && own {
                        looked.changed |= seen.names.insert(key);
                        continue;
                    }
                    let waiting = waiting.unwrap_or_else(|| {
                        looked.fresh.push(name.clone());
                        Waiting {
                            stamp: None,
                            since: Instant::now(),
                        }
                    });
                    memory.waiting.insert(name, waiting);
                }
            }
        }
        // A change in the same moment as the listing may have the same time.
        let past = now_ms() as i64 / 1000 - modified.0 > 3;
        memory.listed = past.then_some(modified);
    }
    let Memory {
        seen: Some(seen),
        waiting,
        listed,
        ..
    } = memory
    else {
        return Ok(looked);
    };
    let (now, settle) = (Instant::now(), Duration::from_millis(*SETTLE_MS));
    let mut longest = Duration::ZERO;
    waiting.retain(|name, file| {
        if bots(name) {
            looked.changed |= seen.names.insert(name_key(name));
            return false;
        }
        let meta = match fs::symlink_metadata(in_folder(&ask.folder, name)) {
            Ok(meta) if meta.is_file() => meta,
            _ => {
                *listed = None;
                return false;
            }
        };
        let times = [
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ];
        let stamp = Some((meta.size(), times));
        if file.stamp != stamp {
            file.stamp = stamp;
            file.since = now;
        }
        // An empty file is a place some browsers keep for a download: what is in it follows.
        if meta.size() == 0 {
            return true;
        }
        let still = now - file.since;
        if still < settle {
            looked.arriving = true;
        } else {
            looked.ready.push(name.clone());
            longest = longest.max(still);
        }
        true
    });
    if looked.arriving && longest < settle + GATHER {
        looked.ready.clear();
    }
    looked.ready.sort();
    Ok(looked)
}

/// What `work` gives on a thread of its own, or `NO_ANSWER` when that takes too long.
fn within<T: Send + 'static>(
    wait: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || tx.send(work()));
    (rx.recv_timeout(wait)).unwrap_or_else(|_| Err(NO_ANSWER.into()))
}

impl Core {
    /// What the person lets `bot` reach.
    pub(super) fn reach(&self, bot: &str) -> rusqlite::Result<Reach> {
        let project = self.project_of(bot)?;
        Ok(Reach {
            workplace: (project.as_ref())
                .and_then(|p| p.workplace.as_deref())
                .map(workplaces::folder),
            project: project.map(|p| p.folder),
            extra: self.store.extra_folders(bot)?,
            whole_disk: self.store.whole_disk(bot)?,
        })
    }

    fn access(&self, bot: &str, folder: &Folder) -> rusqlite::Result<Access> {
        let may = self.decide_alone_with_title(bot, Kind::Read, &folder.path, "", None, false);
        Ok(Access {
            reach: self.reach(bot)?,
            alone: may == Some(APPROVE),
        })
    }

    /// Whether the routine in `frame` has a folder that is not the one it had: then that is
    /// looked at first, and the frame is handled when that is done (`on_folder_checked`).
    pub(super) fn checks_folder(
        &mut self,
        client: u64,
        id: &Value,
        frame: &Value,
    ) -> Result<bool, Refusal> {
        let bot = self.bot_of(frame)?;
        let routine = &frame["routine"];
        let Ok(mut folder) = serde_json::from_value::<Folder>(routine["folder"].clone()) else {
            return Ok(false);
        };
        clean_folder(&mut folder).map_err(|e| ("invalid_routine", e))?;
        if self.folders.checked.is_some() {
            return Ok(false);
        }
        let routines = self.store.routines_without_tokens(&bot).map_err(internal)?;
        let had = (routines.into_iter())
            .find(|r| r.id.is_some() && r.id.as_deref() == routine["id"].as_str())
            .and_then(|r| r.folder);
        if had.as_ref() == Some(&folder) {
            return Ok(false);
        }
        let access = self.access(&bot, &folder).map_err(internal)?;
        let (tx, id, frame) = (self.tx.clone(), id.clone(), frame.clone());
        thread::spawn(move || {
            let result = within(SAVE_WAIT, move || {
                let real = access.folder(Path::new(&folder.path))?;
                // Opened too: macOS then asks about a folder it guards while the person is there.
                fs::read_dir(&real).map_err(|e| unreadable(&e))?;
                folder.path = (real.into_os_string().into_string())
                    .map_err(|_| "The folder's name cannot be read.".to_owned())?;
                Ok(folder)
            });
            let _ = tx.send(Msg::FolderChecked {
                client,
                id,
                frame,
                result,
            });
        });
        Ok(true)
    }

    /// The folder in `frame` was looked at: the frame is handled, with the folder's real path.
    pub(super) fn on_folder_checked(
        &mut self,
        client: u64,
        id: &Value,
        mut frame: Value,
        result: Result<Folder, String>,
    ) {
        let text = |field: &str| frame[field].as_str().unwrap_or_default().to_owned();
        let (command, bot) = (text("type"), text("bot"));
        let done = match result {
            Err(why) => Err(("invalid_routine", why)),
            Ok(folder) => {
                frame["routine"]["folder"] = json!(folder);
                self.held_seen.get_mut().clear();
                self.folders.checked = Some((bot, folder));
                let done = self.request(client, id, &command, &frame);
                self.folders.checked = None;
                done
            }
        };
        match done {
            Ok(None) => {}
            Ok(Some(data)) => self.reply(client, id, &command, Ok(data)),
            Err(e) => self.reply(client, id, &command, Err(e)),
        }
    }

    /// Whether the routine being saved may have `folder`: it was just looked at for `bot`.
    pub(super) fn folder_checked(&self, bot: &str, folder: &Folder) -> bool {
        (self.folders.checked.as_ref()).is_some_and(|(b, f)| b == bot && f == folder)
    }

    /// What was seen in the routine's folder no longer counts: the next look takes in what is
    /// there, and only what comes after it is new.
    pub(super) fn forget_folder(&mut self, bot: &str, routine: &str) -> rusqlite::Result<()> {
        self.folders
            .watched
            .remove(&(bot.to_owned(), routine.to_owned()));
        self.folders.due = 0;
        self.store.forget_folder(bot, routine)
    }

    /// A run of the routine ended: what it left in its folder is looked at now, as its own.
    pub(super) fn folder_run_ended(&mut self, bot: &str, routine: &str) {
        let key = (bot.to_owned(), routine.to_owned());
        if let Some(watched) = self.folders.watched.get_mut(&key) {
            watched.own_run = true;
            watched.due = 0;
            self.folders.due = 0;
        }
    }

    /// Sends a look to every folder whose time it is. Returns how long the core may sleep.
    pub(super) fn look_at_folders(&mut self) -> Duration {
        let now = now_ms();
        if now < self.folders.due {
            return Duration::from_millis(self.folders.due - now).min(TICK);
        }
        let all = match self.store.all_routines() {
            Ok(all) => all,
            Err(e) => {
                log!("routines not read: {e}");
                return TICK;
            }
        };
        let (again, mut next) = (now + *EVERY_MS, u64::MAX);
        let mut live = HashSet::new();
        for (bot, r) in all {
            let (true, Some(folder)) = (r.enabled, r.folder.clone()) else {
                continue;
            };
            let id = r.id.clone().unwrap_or_default();
            let key = (bot.clone(), id.clone());
            live.insert(key.clone());
            let paused = self.is_paused(&bot);
            let watched = self.folders.watched.entry(key).or_default();
            watched.own_run |= r.last_run.as_ref().is_some_and(RoutineRun::in_flight);
            if let Some(out) = &watched.out {
                let hangs = now >= out.since + HANG_MS;
                next = next.min(again);
                if hangs {
                    self.folder_said(&bot, r, Some(NO_ANSWER.into()));
                }
                continue;
            }
            // A paused bot's folder is looked at once more after its run, and then left alone.
            if watched.due <= now && paused && !watched.own_run {
                watched.due = again;
            }
            if watched.due > now {
                next = next.min(watched.due);
                continue;
            }
            watched.due = again;
            next = next.min(again);
            let memory = watched.memory.take();
            if let Err(e) = self.send_look(&bot, &id, folder, memory, now) {
                log!("bot {bot}: routine {id}: its folder is not looked at: {e}");
            }
        }
        self.folders.watched.retain(|key, _| live.contains(key));
        self.folders.due = next;
        Duration::from_millis(next - now).min(TICK)
    }

    fn send_look(
        &mut self,
        bot: &str,
        id: &str,
        folder: Folder,
        memory: Option<Memory>,
        now: u64,
    ) -> rusqlite::Result<()> {
        let mut memory = match memory {
            Some(memory) => memory,
            None => self.stored_memory(bot, id, now)?,
        };
        let since = memory.at.saturating_sub(WRITTEN_MARGIN_MS);
        let written = self.store.written_in(&folder.path, since)?;
        let access = self.access(bot, &folder)?;
        memory.at = now;
        self.counter += 1;
        let number = self.counter;
        let key = (bot.to_owned(), id.to_owned());
        let Some(watched) = self.folders.watched.get_mut(&key) else {
            return Ok(());
        };
        let own_run = std::mem::take(&mut watched.own_run);
        watched.out = Some(Out {
            number,
            since: now,
            own_run,
        });
        let ask = Ask {
            folder,
            access,
            written,
            own_run,
        };
        let (tx, (bot, routine)) = (self.tx.clone(), key);
        thread::spawn(move || {
            let result = look(&mut memory, &ask);
            let _ = tx.send(Msg::FolderLooked {
                bot,
                routine,
                number,
                access: ask.access,
                memory,
                result,
            });
        });
        Ok(())
    }

    /// What was stored of the routine's folder: nothing before its first look.
    fn stored_memory(&self, bot: &str, id: &str, now: u64) -> rusqlite::Result<Memory> {
        let stored = self.store.seen_in_folder(bot, id)?;
        let at = stored.as_ref().map_or(now, |(.., at)| *at);
        let seen = stored.map(|(folder, names, _)| Seen {
            folder,
            names: (names.chunks_exact(8))
                .map(|key| u64::from_le_bytes(key.try_into().expect("eight bytes")))
                .collect(),
        });
        Ok(Memory {
            seen,
            at,
            ..Memory::default()
        })
    }

    fn store_memory(&self, bot: &str, id: &str, memory: &Memory) -> rusqlite::Result<()> {
        let Some(seen) = &memory.seen else {
            return Ok(());
        };
        let names: Vec<u8> = seen.names.iter().flat_map(|k| k.to_le_bytes()).collect();
        (self.store).keep_seen_in_folder(bot, id, seen.folder, &names, memory.at)
    }

    /// A look came back: what it found starts the routine, unless something holds that; then the
    /// files wait, and go with the run that is made when nothing does.
    pub(super) fn on_folder_looked(
        &mut self,
        bot: &str,
        id: &str,
        number: u64,
        access: &Access,
        mut memory: Memory,
        result: Result<Looked, String>,
    ) {
        let key = (bot.to_owned(), id.to_owned());
        let Some(watched) = self.folders.watched.get_mut(&key) else {
            return;
        };
        // Saved anew while the look was out: it was of another folder, or of another time.
        let Some(out) = watched.out.take_if(|out| out.number == number) else {
            return;
        };
        let arriving = result.as_ref().is_ok_and(|looked| looked.arriving);
        watched.due = now_ms() + if arriving { *SETTLE_MS } else { *EVERY_MS };
        // A run of its own that began since may have left files this look took for others'.
        if watched.own_run
            && !out.own_run
            && let Ok(looked) = &result
        {
            for name in &looked.fresh {
                memory.waiting.remove(name);
            }
            memory.listed = None;
            watched.memory = Some(memory);
            watched.due = 0;
            self.folders.due = 0;
            return;
        }
        self.folders.due = self.folders.due.min(watched.due);
        let routines = self.store.routines_without_tokens(bot).unwrap_or_default();
        let Some(r) = (routines.into_iter())
            .find(|r| r.id.as_deref() == Some(id) && r.enabled && r.folder.is_some())
        else {
            return;
        };
        let looked = match result {
            Ok(looked) => looked,
            Err(why) => {
                // What is there when it can be looked at again is not new.
                watched.memory = Some(Memory {
                    at: memory.at,
                    ..Memory::default()
                });
                if let Err(e) = self.store.forget_folder(bot, id) {
                    log!("bot {bot}: routine {id}: its folder is not forgotten: {e}");
                }
                return self.folder_said(bot, r, Some(why));
            }
        };
        let Some(r) = self.folder_fine(bot, r) else {
            return;
        };
        let starts = !looked.ready.is_empty() && self.may_start(bot, &r, access);
        if starts && let Some(seen) = &mut memory.seen {
            for name in &looked.ready {
                seen.names.insert(name_key(name));
                memory.waiting.remove(name);
            }
        }
        // Stored before the run is: a stop of the service between the two starts nothing twice.
        if (starts || looked.changed)
            && let Err(e) = self.store_memory(bot, id, &memory)
        {
            log!("bot {bot}: routine {id}: what its folder holds is not stored: {e}");
            return;
        }
        if let Some(watched) = self.folders.watched.get_mut(&key) {
            watched.memory = Some(memory);
        }
        if starts {
            self.start_on_files(bot, r, &looked.ready);
        }
    }

    /// Whether the routine can start now. A rule that holds it is recorded as a skipped run, many
    /// in a row as one.
    fn may_start(&mut self, bot: &str, r: &Routine, access: &Access) -> bool {
        // What the bot may read was changed since: the next look is by the new rule.
        let same = (r.folder.as_ref())
            .and_then(|folder| self.access(bot, folder).ok())
            .is_some_and(|now| now == *access);
        if !same || self.is_paused(bot) || !self.free(bot) {
            return false;
        }
        // The precheck is for the start itself.
        let probe = Routine {
            precheck: None,
            ..r.clone()
        };
        let held = match self.gate(bot, &probe, true, true) {
            Gate::Skip(reason, detail) => Some((reason, detail)),
            _ if self.starts_too_often(bot, r, "folder") => Some(("rate", None)),
            _ => None,
        };
        let Some((reason, detail)) = held else {
            return true;
        };
        // Looked at again less often, and recorded once: the files wait.
        let key = (bot.to_owned(), r.id.clone().unwrap_or_default());
        if let Some(watched) = self.folders.watched.get_mut(&key) {
            watched.due = now_ms() + HELD_LOOKS * *EVERY_MS;
        }
        let last = r.last_run.as_ref();
        if last.is_none_or(|run| run.reason.as_deref() != Some(reason)) {
            self.skip_run(bot, r.clone(), reason, detail, Some("folder"), None);
        }
        false
    }

    fn start_on_files(&mut self, bot: &str, mut r: Routine, names: &[String]) {
        let Some(folder) = &r.folder else {
            return;
        };
        let data = told(folder, names);
        r.last_check = Some(Check {
            at_ms: now_ms(),
            changed: true,
            ..Check::default()
        });
        let start = Start {
            scheduled: true,
            untrusted: true,
            ..Start::new(
                r,
                Some("folder"),
                "folder",
                "folder this routine watches",
                &data,
                None,
                Notify::None,
            )
        };
        self.start_routine(bot, start);
    }

    /// The folder can be looked at. Gives the routine as it is stored now.
    fn folder_fine(&mut self, bot: &str, mut r: Routine) -> Option<Routine> {
        if r.last_check.as_ref().is_none_or(|c| c.error.is_some()) {
            self.folder_said(bot, r.clone(), None);
            let id = r.id.clone();
            let routines = self.store.routines_without_tokens(bot).ok()?;
            r = routines.into_iter().find(|r| r.id == id)?;
        }
        Some(r)
    }

    /// Keeps why the folder cannot be looked at, or that it can. Stored only when that changes,
    /// so that a folder that stays away costs nothing.
    fn folder_said(&mut self, bot: &str, mut r: Routine, error: Option<String>) {
        let known = r.last_check.as_ref();
        if known.is_some_and(|c| c.error == error) {
            return;
        }
        r.last_check = Some(Check {
            at_ms: now_ms(),
            error,
            ..Check::default()
        });
        self.store_routine(bot, &r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finished_files_with_the_ending_count() {
        for name in ["Scan.PDF", "a.b.pdf"] {
            assert!(counts(name, Some("pdf")), "{name}");
        }
        for name in [
            "pdf",
            ".hidden.pdf",
            "~$letter.pdf",
            "a.pdf.crdownload",
            "a.pdf.part",
            "a.pdf.sb-1a2b-x",
            "a.txt",
        ] {
            assert!(!counts(name, Some("pdf")), "{name}");
        }
        assert!(counts("README", None));
        assert!(!counts("a.Download", None));
    }

    #[test]
    fn a_file_that_grows_is_not_ready() {
        let dir = std::env::temp_dir().join(format!("appd-growing-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = real_path(&dir).unwrap();
        let ask = Ask {
            folder: Folder {
                path: dir.to_str().unwrap().into(),
                ending: None,
            },
            access: Access {
                reach: Reach {
                    project: None,
                    workplace: None,
                    extra: Vec::new(),
                    whole_disk: true,
                },
                alone: true,
            },
            written: HashSet::new(),
            own_run: false,
        };
        let mut memory = Memory::default();
        look(&mut memory, &ask).unwrap();
        let file = dir.join("scan.pdf");
        let long_ago = |memory: &mut Memory| {
            memory.waiting.get_mut("scan.pdf").unwrap().since -= Duration::from_secs(10);
        };
        for size in 1..4 {
            fs::write(&file, vec![b'x'; size]).unwrap();
            let looked = look(&mut memory, &ask).unwrap();
            assert!(looked.ready.is_empty() && looked.arriving, "{size}");
            long_ago(&mut memory);
        }
        assert_eq!(look(&mut memory, &ask).unwrap().ready, ["scan.pdf"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
