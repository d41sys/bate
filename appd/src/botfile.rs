//! A bot in one file: its instructions and look, skills, routines, notes (when asked) and the
//! names and addresses of its connectors, as JSON with a format version. The file comes from
//! anywhere, so every part is checked by the rules that apply when the person enters it by
//! hand, before anything is made. The format is in `PROTOCOL.md`.

use crate::core::{
    check_avatar, check_bot_name, check_color, check_connector, check_connector_name,
    check_instructions, clean_routine,
};
use crate::memory::{self, MAX_NOTE, Place};
use crate::store::{BotRow, Profile, Store};
use crate::{download, paths, skills, sys};
use proto::connectors::{Connector, Transport};
use proto::routines::{ActiveHours, Routine, Schedule};
use proto::skills::{self as skill_rules, DIR, FILE, Skill};
use ring::aead;
use ring::digest;
use ring::hkdf::{self, KeyType};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Most bytes of a file, checked before it is parsed.
const MAX_BYTES: u64 = 16 << 20;
const FORMAT: &str = "bate-bot";
const VERSION: u64 = 1;
#[cfg_attr(not(test), allow(dead_code))]
const ENC_FORMAT: &str = "bate-bot-enc";
#[cfg_attr(not(test), allow(dead_code))]
const ENC_VERSION: u64 = 1;
#[cfg_attr(not(test), allow(dead_code))]
const SALT_LEN: usize = 32;
#[cfg_attr(not(test), allow(dead_code))]
const NONCE_LEN: usize = 12;
/// Length in bytes of a caller-supplied 256-bit snapshot sync key.
#[cfg_attr(not(test), allow(dead_code))]
pub const SYNC_KEY_LEN: usize = 32;
#[cfg_attr(not(test), allow(dead_code))]
const HKDF_INFO: &[u8] = b"bate-bot-snapshot-v1";
const MOST_SKILLS: usize = 50;
const MOST_CONNECTORS: usize = 50;
const MOST_NOTES: usize = 500;
const MOST_ROUTINES: usize = 50;
/// A skill: as many files and folders and as deep as `skills::install` takes.
const MOST_ENTRIES: usize = 500;
const MOST_DEPTH: usize = 12;
/// Most bytes of a skill's `SKILL.md`, as the service reads it.
const MAX_SKILL_MD: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BotFile {
    format: String,
    version: u64,
    name: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    avatar: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    skills: Vec<FileSkill>,
    #[serde(default)]
    routines: Vec<FileRoutine>,
    #[serde(default)]
    notes: Vec<FileText>,
    #[serde(default)]
    connectors: Vec<FileConnector>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSkill {
    name: String,
    files: Vec<SkillFile>,
}

/// A note, or (`SkillFile`) a file of a skill: both are text.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileText {
    name: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillFile {
    /// Relative to the skill's folder, with `/` between parts.
    path: String,
    text: String,
    /// The owner can run it (a script); absent: not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    runnable: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileRoutine {
    name: String,
    prompt: String,
    #[serde(default)]
    schedule: Option<Schedule>,
    #[serde(default)]
    webhook: bool,
    #[serde(default)]
    chat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_hours: Option<ActiveHours>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cooldown_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dedupe_history: Option<u32>,
}

/// A connector without what signs it in: no headers, no environment, no tokens.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileConnector {
    name: String,
    address: Address,
    #[serde(default)]
    oauth: bool,
    #[serde(default)]
    client_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Address {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Http {
        url: String,
    },
}

impl Address {
    fn text(&self) -> String {
        match self {
            Address::Http { url } => url.clone(),
            Address::Stdio { command, args } => std::iter::once(command)
                .chain(args)
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

/// A file that passed every check, as what would be made.
pub struct Checked {
    name: String,
    profile: Profile,
    skills: Vec<(Skill, Vec<SkillFile>)>,
    routines: Vec<Routine>,
    notes: Vec<FileText>,
    connectors: Vec<(Connector, String)>,
}

fn short(s: &str) -> String {
    let mut t: String = s.chars().take(40).collect();
    if s.chars().nth(40).is_some() {
        t.push('…');
    }
    t
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The address without a user name, a query or a fragment, where a key could be.
fn plain_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let host = authority.rsplit('@').next().unwrap_or_default();
    if path.is_empty() {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}/{path}")
    }
}

/// Writes the bot's file to `exports/` in the service's home and gives its path, and the
/// connectors whose command went in with arguments (name and the command line as written),
/// where a key could be. What the import would refuse is refused here too.
pub fn export(
    store: &Store,
    bot: &str,
    notes: bool,
    now: u64,
) -> Result<(String, Vec<(String, String)>), String> {
    let row = store.bot(bot).map_err(err)?.ok_or("no such bot")?;
    let profile = store.profile(bot).map_err(err)?;
    let file = BotFile {
        format: FORMAT.into(),
        version: VERSION,
        name: row.name,
        instructions: profile.instructions,
        avatar: profile.avatar,
        color: profile.color,
        skills: skills_of(bot)?,
        // A start after another bot names a bot of this Mac: it does not travel, and a routine
        // with nothing else to start it would not load.
        routines: (store.routines(bot).map_err(err)?.into_iter())
            // A routine that only a watch starts reads a connector of this Mac: it does not travel.
            .filter(|r| r.schedule.is_some() || r.webhook || r.chat)
            .map(|r| FileRoutine {
                name: r.name,
                prompt: r.prompt,
                schedule: r.schedule,
                webhook: r.webhook,
                chat: r.chat,
                active_hours: r.active_hours,
                cooldown_secs: r.cooldown_secs,
                dedupe_history: r.dedupe_history,
            })
            .collect(),
        notes: if notes { notes_of(bot)? } else { Vec::new() },
        connectors: (store.connectors(bot).map_err(err)?.into_iter())
            .map(|c| FileConnector {
                name: c.name,
                address: match c.transport {
                    Transport::Http { url, .. } => Address::Http {
                        url: plain_url(&url),
                    },
                    Transport::Stdio { command, args, .. } => Address::Stdio { command, args },
                },
                oauth: c.oauth,
                client_id: c.client_id,
            })
            .collect(),
    };
    let to_check: Vec<(String, String)> = (file.connectors.iter())
        .filter(|c| matches!(&c.address, Address::Stdio { args, .. } if !args.is_empty()))
        .map(|c| (c.name.clone(), c.address.text()))
        .collect();
    let bytes = serde_json::to_vec_pretty(&file).map_err(err)?;
    // As the importing side reads it, so a file made here can always be imported.
    let value: Value = serde_json::from_slice(&bytes).map_err(err)?;
    check(serde_json::from_value(value).map_err(err)?, now)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let dir = paths::home().join("exports");
    sys::create_private_dir(&dir).map_err(err)?;
    let path =
        write_new(&dir, bot, now, &bytes).map_err(|e| format!("the file was not written: {e}"))?;
    Ok((path.to_string_lossy().into_owned(), to_check))
}

/// Writes a bot's file under a name no file has: the time in it, or the next one free after it
/// (a bot exported twice in one millisecond).
fn write_new(dir: &Path, bot: &str, now: u64, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    let mut at = now;
    loop {
        let path = dir.join(format!("bate-bot-{bot}-{at}.batebot"));
        let opened = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match opened {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => at += 1,
            opened => {
                std::io::Write::write_all(&mut opened?, bytes)?;
                return Ok(path);
            }
        }
    }
}

fn too_big() -> String {
    format!("a bot file may be at most {} MiB", MAX_BYTES >> 20)
}

/// The bot's skills with their files as text. A file that is not text, or a link, is not
/// carried: the export is refused and says which.
fn skills_of(bot: &str) -> Result<Vec<FileSkill>, String> {
    let Some(dir) = memory::folder(bot, DIR).map_err(err)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    // Bytes so far, over all skills.
    let mut bytes = 0;
    for skill in skills::list_in(&dir).map_err(err)? {
        let folder = dir.subdir(&skill.name, false).map_err(err)?;
        let mut files = Vec::new();
        collect(
            &folder,
            "",
            0,
            &mut files,
            &mut (0, &mut bytes),
            &skill.name,
        )?;
        found.push(FileSkill {
            name: skill.name,
            files,
        });
    }
    Ok(found)
}

fn collect(
    dir: &sys::Dir,
    prefix: &str,
    depth: usize,
    files: &mut Vec<SkillFile>,
    seen: &mut (usize, &mut u64),
    skill: &str,
) -> Result<(), String> {
    if depth > MOST_DEPTH {
        return Err(format!(
            "the skill `{skill}` is more than {MOST_DEPTH} folders deep"
        ));
    }
    let mut names = dir.names().map_err(err)?;
    names.sort();
    for name in names {
        seen.0 += 1;
        if seen.0 > MOST_ENTRIES {
            return Err(format!(
                "the skill `{skill}` has more than {MOST_ENTRIES} files and folders"
            ));
        }
        let path = format!("{prefix}{name}");
        if let Ok(folder) = dir.subdir(&name, false) {
            collect(&folder, &format!("{path}/"), depth + 1, files, seen, skill)?;
            continue;
        }
        let Some(file) = dir.regular(&name).map_err(err)? else {
            return Err(format!(
                "the skill `{skill}`: {path} is a link or a special file, so it cannot go in the file"
            ));
        };
        let runnable = file.metadata().map_err(err)?.permissions().mode() & 0o100 != 0;
        let mut bytes = Vec::new();
        let left = MAX_BYTES - *seen.1 + 1;
        file.take(left).read_to_end(&mut bytes).map_err(err)?;
        *seen.1 += bytes.len() as u64;
        if *seen.1 > MAX_BYTES {
            return Err(too_big());
        }
        let text = String::from_utf8(bytes).map_err(|_| {
            format!("the skill `{skill}`: {path} is not text, so it cannot go in the file")
        })?;
        files.push(SkillFile {
            path,
            text,
            runnable,
        });
    }
    Ok(())
}

fn notes_of(bot: &str) -> Result<Vec<FileText>, String> {
    let place = Place::bot(bot);
    let mut notes = Vec::new();
    for note in memory::list(&place).map_err(err)? {
        if note.bytes > MAX_NOTE as u64 {
            return Err(format!(
                "the note {} is larger than {} KiB, so it cannot go in the file: shorten it, or leave the notes out",
                short(&note.name),
                MAX_NOTE >> 10
            ));
        }
        // Gone since it was listed: not there to carry.
        if let Some(text) = memory::read(&place, &note.name).map_err(err)? {
            notes.push(FileText {
                name: note.name,
                text,
            });
        }
    }
    Ok(notes)
}

/// Opens the file once, never through a link, and reads at most `MAX_BYTES` of it; these bytes
/// are what the preview and the import both work on.
fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::OpenOptions::new()
        .read(true)
        // Not a link, and not a pipe that would wait.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => format!("{} is a link: choose the file itself", path.display()),
            _ => format!("cannot open {}: {e}", path.display()),
        })?;
    let meta = file.metadata().map_err(err)?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > MAX_BYTES {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    // One byte more than allowed: the file may have grown since it was measured.
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    download::hex(digest::digest(&digest::SHA256, bytes).as_ref())
}

/// The file at `path`, checked, and the SHA-256 of the bytes that were checked (hex).
pub fn read(path: &Path, now: u64) -> Result<(Checked, String), String> {
    let bytes = read_bytes(path)?;
    let sum = sha256_hex(&bytes);
    Ok((parse(&bytes, now)?, sum))
}

fn parse_bot_file(bytes: &[u8]) -> Result<BotFile, String> {
    let not_ours = || "this is not a Bate bot file".to_owned();
    let value: Value = serde_json::from_slice(bytes).map_err(|_| not_ours())?;
    if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(not_ours());
    }
    match value.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(newer) if newer > VERSION => {
            return Err(format!(
                "this file is of format version {newer}; this Bate reads up to version {VERSION}. Update Bate to import it"
            ));
        }
        _ => return Err("the file's `version` is not one this Bate knows".into()),
    }
    serde_json::from_value(value).map_err(|e| format!("the bot file is not valid: {e}"))
}

fn parse(bytes: &[u8], now: u64) -> Result<Checked, String> {
    check(parse_bot_file(bytes)?, now)
}

/// Every part by the rule that applies when it is entered by hand.
fn check(file: BotFile, now: u64) -> Result<Checked, String> {
    let name = file.name.trim().to_owned();
    check_bot_name(&name)?;
    check_instructions(&file.instructions)?;
    check_avatar(&file.avatar)?;
    check_color(&file.color)?;
    let profile = Profile {
        instructions: file.instructions,
        avatar: file.avatar,
        color: file.color,
    };

    let at_most = |what: &str, n: usize, most: usize| {
        if n > most {
            return Err(format!("a bot file may hold at most {most} {what}"));
        }
        Ok(())
    };
    at_most("skills", file.skills.len(), MOST_SKILLS)?;
    let mut skills = Vec::new();
    for s in file.skills {
        if skills.iter().any(|(k, _): &(Skill, _)| k.name == s.name) {
            return Err(format!(
                "the skill `{}` is in the file twice",
                short(&s.name)
            ));
        }
        skills.push(check_skill(s)?);
    }

    at_most("routines", file.routines.len(), MOST_ROUTINES)?;
    let mut routines = Vec::new();
    for r in file.routines {
        let mut routine = Routine {
            id: Some(sys::random_hex(4)),
            name: r.name,
            prompt: r.prompt,
            // A routine that arrives does nothing until the person turns it on.
            enabled: false,
            schedule: r.schedule,
            webhook: r.webhook,
            webhook_hmac_header: None,
            has_webhook_secret: false,
            webhook_rate_limit: None,
            chat: r.chat,
            hook_token: r.webhook.then(|| sys::random_hex(16)),
            hook_url: None,
            anchor: None,
            next_run_ms: None,
            last_run: None,
            precheck: None,
            watch: None,
            deliver_channel: None,
            deliver_chat: None,
            output_schema: None,
            active_hours: r.active_hours,
            cooldown_secs: r.cooldown_secs,
            dedupe_history: r.dedupe_history,
            backoff: None,
            after: None,
            until_ms: None,
            last_check: None,
        };
        let shown = short(&routine.name);
        let wrong = |e: String| format!("the routine `{shown}`: {e}");
        clean_routine(&mut routine).map_err(wrong)?;
        if let Some(s) = &routine.schedule {
            routine.anchor = Some(crate::schedule::anchor_today(s, now).map_err(wrong)?);
        }
        routines.push(routine);
    }

    at_most("notes", file.notes.len(), MOST_NOTES)?;
    let mut seen = HashSet::new();
    for n in &file.notes {
        let wrong = |e: &str| format!("the note `{}`: {e}", short(&n.name));
        memory::check_name(&n.name).map_err(|e| wrong(&e))?;
        if n.text.len() > MAX_NOTE {
            return Err(wrong(&format!("is larger than {} KiB", MAX_NOTE >> 10)));
        }
        // Names that differ in case are one file on a Mac.
        if !seen.insert(n.name.to_lowercase()) {
            return Err(wrong("is in the file twice"));
        }
    }

    at_most("connectors", file.connectors.len(), MOST_CONNECTORS)?;
    let mut connectors = Vec::new();
    for c in file.connectors {
        let wrong = |e: String| format!("the connector `{}`: {e}", short(&c.name));
        check_connector_name(&c.name).map_err(wrong)?;
        if connectors
            .iter()
            .any(|(k, _): &(Connector, String)| k.name == c.name)
        {
            return Err(wrong("is in the file twice".into()));
        }
        let address = c.address.text();
        let transport = match c.address {
            Address::Http { url } => Transport::Http {
                url,
                headers: Default::default(),
            },
            Address::Stdio { command, args } => Transport::Stdio {
                command,
                args,
                env: Default::default(),
            },
        };
        let connector = Connector {
            name: c.name.clone(),
            // To look at: off until the person has seen what it is and turns it on.
            enabled: false,
            transport,
            oauth: c.oauth,
            client_id: c.client_id,
            signed_in: None,
            tool_filter: None,
        };
        check_connector(&connector).map_err(wrong)?;
        connectors.push((connector, address));
    }

    Ok(Checked {
        name,
        profile,
        skills,
        routines,
        notes: file.notes,
        connectors,
    })
}

fn check_skill(s: FileSkill) -> Result<(Skill, Vec<SkillFile>), String> {
    let wrong = |e: String| format!("the skill `{}`: {e}", short(&s.name));
    skill_rules::check_name(&s.name).map_err(wrong)?;
    let mut files = HashSet::new();
    let mut folders = HashSet::new();
    for f in &s.files {
        // Each part is a plain name: nothing that goes up, starts at the root or is empty.
        let parts: Vec<&str> = f.path.split('/').collect();
        let plain = |p: &&str| {
            !(p.is_empty()
                || *p == "."
                || *p == ".."
                || p.len() > 255
                || p.chars().any(|c| c.is_control() || c == '\\'))
        };
        if !parts.iter().all(plain) {
            return Err(wrong(format!(
                "`{}` is not a path inside the skill's folder",
                short(&f.path)
            )));
        }
        if parts.len() > MOST_DEPTH + 1 {
            return Err(wrong(format!("{} is too deep", short(&f.path))));
        }
        if f.text.contains('\0') {
            return Err(wrong(format!("{} is not text", short(&f.path))));
        }
        // Names that differ in case are one file on a Mac.
        let key = f.path.to_lowercase();
        if !files.insert(key.clone()) {
            return Err(wrong(format!("{} is in the file twice", short(&f.path))));
        }
        for end in key.match_indices('/').map(|(i, _)| i) {
            folders.insert(key[..end].to_owned());
        }
    }
    if let Some(both) = files.intersection(&folders).next() {
        return Err(wrong(format!(
            "{} is both a file and a folder",
            short(both)
        )));
    }
    if files.len() + folders.len() > MOST_ENTRIES {
        return Err(wrong(format!(
            "it has more than {MOST_ENTRIES} files and folders"
        )));
    }
    let Some(main) = s.files.iter().find(|f| f.path == FILE) else {
        return Err(wrong(format!("it has no {FILE}")));
    };
    if main.text.len() > MAX_SKILL_MD {
        return Err(wrong(format!(
            "{FILE} is larger than {} KiB",
            MAX_SKILL_MD >> 10
        )));
    }
    let skill = skill_rules::parse(&main.text).map_err(wrong)?;
    if skill.name != s.name {
        return Err(wrong(format!("{FILE} names `{}`", short(&skill.name))));
    }
    Ok((skill, s.files))
}

/// What the file holds, for the person to see before anything is made.
pub fn preview(file: &Checked, sha256: &str) -> Value {
    json!({
        "name": file.name,
        "instructionsLength": file.profile.instructions.chars().count(),
        "skills": file.skills.iter().map(|(s, files)| {
            let mut shown = json!({"name": s.name, "description": s.description, "files": files.len(), "runsScripts": files.iter().any(|f| f.runnable)});
            if let Some(author) = &s.author {
                shown["author"] = json!(author);
            }
            shown
        }).collect::<Vec<_>>(),
        "routines": file.routines.iter().map(|r| json!({"name": r.name, "schedule": r.schedule, "webhook": r.webhook, "chat": r.chat})).collect::<Vec<_>>(),
        "notes": file.notes.len(),
        "connectors": file.connectors.iter().map(|(c, address)| json!({"name": c.name, "address": address})).collect::<Vec<_>>(),
        "sha256": sha256,
    })
}

/// The first of `name`, `name 2`, `name 3`… that no bot has, cut to fit the name's length.
fn free_name(name: &str, taken: &[String]) -> String {
    let free = |n: &str| !taken.contains(&n.to_lowercase());
    if free(name) {
        return name.to_owned();
    }
    (2..)
        .map(|n| {
            let suffix = format!(" {n}");
            let room = 80 - suffix.len();
            format!("{}{suffix}", name.chars().take(room).collect::<String>())
        })
        .find(|n| free(n))
        .expect("the numbers do not run out")
}

/// Makes the bot: its folder with notes and skills, then its rows in one transaction. If any
/// part fails, no row and no folder is left.
pub fn import(store: &Store, file: Checked, now: u64) -> Result<BotRow, String> {
    let taken: Vec<String> = (store.bots().map_err(err)?.into_iter())
        .map(|b| b.name.to_lowercase())
        .collect();
    let name = free_name(&file.name, &taken);
    // A fresh id: never one with a row or a folder, whose folder a failure would remove.
    let (id, dir) = loop {
        let id = sys::random_hex(4);
        let dir = paths::bot_dir(&id);
        if store.bot(&id).map_err(err)?.is_none() && fs::symlink_metadata(&dir).is_err() {
            break (id, dir);
        }
    };
    let made = (|| {
        sys::create_private_dir(&dir).map_err(|e| format!("cannot make the bot's folder: {e}"))?;
        let place = Place::bot(&id);
        for n in &file.notes {
            memory::write(&place, &n.name, n.text.as_bytes())
                .map_err(|e| format!("cannot write the note {}: {e}", short(&n.name)))?;
        }
        for (skill, files) in &file.skills {
            let files: Vec<(&str, &str, bool)> = files
                .iter()
                .map(|f| (&*f.path, &*f.text, f.runnable))
                .collect();
            skills::install_texts(&id, &skill.name, &files)?;
        }
        let connectors: Vec<Connector> = file.connectors.iter().map(|(c, _)| c.clone()).collect();
        store
            .create_bot_with(
                &id,
                &name,
                now,
                Some((&file.profile, &file.routines, &connectors)),
            )
            .map_err(err)
    })();
    if made.is_err() {
        // Ours alone: nothing has run in it.
        let _ = fs::remove_dir_all(&dir);
    }
    made
}

/// Versioned end-to-end encrypted envelope for a bot snapshot (Wave 24C sync foundation).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EncryptedBotSnapshot {
    pub format: String,
    pub version: u64,
    pub manifest_digest: String,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

/// Deterministic SHA-256 digests of each logical section of a `BotFile`, excluding secrets.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotManifest {
    pub profile: String,
    pub skills: BTreeMap<String, String>,
    pub routines: BTreeMap<String, String>,
    pub notes: BTreeMap<String, String>,
    pub connectors: BTreeMap<String, String>,
}

/// Sorted added, changed, and removed item names for a single manifest section.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionDiff {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl SectionDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

/// Component-level delta between two [`BotManifest`] instances.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDiff {
    pub profile_changed: bool,
    pub skills: SectionDiff,
    pub routines: SectionDiff,
    pub notes: SectionDiff,
    pub connectors: SectionDiff,
}

#[cfg_attr(not(test), allow(dead_code))]
impl ManifestDiff {
    pub fn is_empty(&self) -> bool {
        !self.profile_changed
            && self.skills.is_empty()
            && self.routines.is_empty()
            && self.notes.is_empty()
            && self.connectors.is_empty()
    }
}

#[cfg_attr(not(test), allow(dead_code))]
struct SnapshotKeyLen;

impl KeyType for SnapshotKeyLen {
    fn len(&self) -> usize {
        SYNC_KEY_LEN
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn is_lower_hex_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg_attr(not(test), allow(dead_code))]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn decode_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("invalid hex length".into());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0]).ok_or_else(|| "invalid hex character".to_owned())?;
        let lo = hex_nibble(pair[1]).ok_or_else(|| "invalid hex character".to_owned())?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

#[cfg_attr(not(test), allow(dead_code))]
fn snapshot_aad(format: &str, version: u64, manifest_digest: &str) -> Vec<u8> {
    format!("{format}:v{version}:{manifest_digest}").into_bytes()
}

#[cfg_attr(not(test), allow(dead_code))]
fn derive_aead_key(
    key: &[u8; SYNC_KEY_LEN],
    salt: &[u8; SALT_LEN],
) -> Result<aead::LessSafeKey, String> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(key);
    let okm = prk
        .expand(&[HKDF_INFO], SnapshotKeyLen)
        .map_err(|_| "could not derive snapshot key".to_owned())?;
    let mut raw = [0u8; SYNC_KEY_LEN];
    okm.fill(&mut raw)
        .map_err(|_| "could not expand snapshot key".to_owned())?;
    let unbound = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &raw)
        .map_err(|_| "could not initialize snapshot cipher".to_owned())?;
    Ok(aead::LessSafeKey::new(unbound))
}

/// Builds a deterministic [`BotManifest`] from a `BotFile` JSON payload without any secrets.
#[cfg_attr(not(test), allow(dead_code))]
pub fn build_manifest(bot_json: &[u8]) -> Result<BotManifest, String> {
    #[derive(Serialize)]
    struct CanonicalProfile<'a> {
        name: &'a str,
        instructions: &'a str,
        avatar: &'a str,
        color: &'a str,
    }

    #[derive(Serialize)]
    struct CanonicalSkillFile<'a> {
        path: &'a str,
        runnable: bool,
        text: &'a str,
    }

    if bot_json.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let file = parse_bot_file(bot_json)?;

    let profile = sha256_hex(
        &serde_json::to_vec(&CanonicalProfile {
            name: &file.name,
            instructions: &file.instructions,
            avatar: &file.avatar,
            color: &file.color,
        })
        .map_err(err)?,
    );

    let mut skills = BTreeMap::new();
    for skill in &file.skills {
        let mut files: Vec<CanonicalSkillFile<'_>> = skill
            .files
            .iter()
            .map(|f| CanonicalSkillFile {
                path: &f.path,
                runnable: f.runnable,
                text: &f.text,
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(b.path));
        let hash = sha256_hex(&serde_json::to_vec(&files).map_err(err)?);
        skills.insert(skill.name.clone(), hash);
    }

    let mut routine_buckets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for routine in &file.routines {
        let mut canonical_schedule = routine.schedule.clone();
        if let Some(sched) = &mut canonical_schedule {
            sched.days_of_week.sort();
            sched.days_of_week.dedup();
        }
        let canonical = FileRoutine {
            name: routine.name.clone(),
            prompt: routine.prompt.clone(),
            schedule: canonical_schedule,
            webhook: routine.webhook,
            chat: routine.chat,
            active_hours: routine.active_hours.clone(),
            cooldown_secs: routine.cooldown_secs,
            dedupe_history: routine.dedupe_history,
        };
        let hash = sha256_hex(&serde_json::to_vec(&canonical).map_err(err)?);
        routine_buckets
            .entry(routine.name.clone())
            .or_default()
            .push(hash);
    }
    let mut routines = BTreeMap::new();
    for (name, mut hashes) in routine_buckets {
        let hash = match hashes.as_slice() {
            [single] => single.clone(),
            _ => {
                hashes.sort();
                sha256_hex(&serde_json::to_vec(&hashes).map_err(err)?)
            }
        };
        routines.insert(name, hash);
    }

    let mut notes = BTreeMap::new();
    for note in &file.notes {
        notes.insert(note.name.clone(), sha256_hex(note.text.as_bytes()));
    }

    let mut connectors = BTreeMap::new();
    for connector in &file.connectors {
        let canonical = FileConnector {
            name: connector.name.clone(),
            address: match &connector.address {
                Address::Http { url } => Address::Http {
                    url: plain_url(url),
                },
                Address::Stdio { command, args } => Address::Stdio {
                    command: command.clone(),
                    args: args.clone(),
                },
            },
            oauth: connector.oauth,
            client_id: connector.client_id.clone(),
        };
        let hash = sha256_hex(&serde_json::to_vec(&canonical).map_err(err)?);
        connectors.insert(connector.name.clone(), hash);
    }

    Ok(BotManifest {
        profile,
        skills,
        routines,
        notes,
        connectors,
    })
}

/// Computes the canonical 64-char lowercase hex SHA-256 digest of a [`BotManifest`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn manifest_digest(manifest: &BotManifest) -> Result<String, String> {
    Ok(sha256_hex(&serde_json::to_vec(manifest).map_err(err)?))
}

#[cfg_attr(not(test), allow(dead_code))]
fn diff_section(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> SectionDiff {
    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    for (name, old_hash) in old {
        match new.get(name) {
            None => removed.push(name.clone()),
            Some(new_hash) if new_hash != old_hash => changed.push(name.clone()),
            Some(_) => {}
        }
    }
    for name in new.keys() {
        if !old.contains_key(name) {
            added.push(name.clone());
        }
    }
    SectionDiff {
        added,
        changed,
        removed,
    }
}

/// Computes the exact added, changed, and removed items between two manifests.
#[cfg_attr(not(test), allow(dead_code))]
pub fn diff_manifests(old: &BotManifest, new: &BotManifest) -> ManifestDiff {
    ManifestDiff {
        profile_changed: old.profile != new.profile,
        skills: diff_section(&old.skills, &new.skills),
        routines: diff_section(&old.routines, &new.routines),
        notes: diff_section(&old.notes, &new.notes),
        connectors: diff_section(&old.connectors, &new.connectors),
    }
}

/// Seals a `BotFile` JSON payload into a versioned [`EncryptedBotSnapshot`] using HKDF-SHA256
/// and ChaCha20-Poly1305 AEAD, binding `(format, version, manifest_digest)` as AAD.
#[cfg_attr(not(test), allow(dead_code))]
pub fn seal_snapshot(plaintext_json: &[u8], key: &[u8; SYNC_KEY_LEN]) -> Result<Vec<u8>, String> {
    if plaintext_json.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let manifest = build_manifest(plaintext_json)?;
    let digest_hex = manifest_digest(&manifest)?;

    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    rng.fill(&mut salt)
        .map_err(|_| "could not generate snapshot salt".to_owned())?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| "could not generate snapshot nonce".to_owned())?;

    let aead_key = derive_aead_key(key, &salt)?;
    let aad = snapshot_aad(ENC_FORMAT, ENC_VERSION, &digest_hex);
    let mut in_out = plaintext_json.to_vec();
    aead_key
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce_bytes),
            aead::Aad::from(aad),
            &mut in_out,
        )
        .map_err(|_| "could not encrypt snapshot".to_owned())?;

    let envelope = EncryptedBotSnapshot {
        format: ENC_FORMAT.into(),
        version: ENC_VERSION,
        manifest_digest: digest_hex,
        salt: download::hex(&salt),
        nonce: download::hex(&nonce_bytes),
        ciphertext: download::hex(&in_out),
    };
    let encoded = serde_json::to_vec(&envelope).map_err(err)?;
    if encoded.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    Ok(encoded)
}

/// Verifies and decrypts an [`EncryptedBotSnapshot`] envelope, returning the plaintext `BotFile`
/// JSON bytes and the verified `manifest_digest`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn open_snapshot(
    envelope_bytes: &[u8],
    key: &[u8; SYNC_KEY_LEN],
) -> Result<(Vec<u8>, String), String> {
    if envelope_bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let value: Value = serde_json::from_slice(envelope_bytes)
        .map_err(|_| "this is not an encrypted Bate bot snapshot".to_owned())?;
    if value.get("format").and_then(Value::as_str) != Some(ENC_FORMAT) {
        return Err("this is not an encrypted Bate bot snapshot".into());
    }
    match value.get("version").and_then(Value::as_u64) {
        Some(ENC_VERSION) => {}
        Some(newer) if newer > ENC_VERSION => {
            return Err(format!(
                "this snapshot is of format version {newer}; this Bate reads up to version {ENC_VERSION}"
            ));
        }
        _ => return Err("the snapshot's `version` is not one this Bate knows".into()),
    }
    let envelope: EncryptedBotSnapshot = serde_json::from_value(value)
        .map_err(|e| format!("the encrypted snapshot is not valid: {e}"))?;
    if !is_lower_hex_sha256(&envelope.manifest_digest) {
        return Err("the snapshot's manifest digest is not 64 lowercase hex digits".into());
    }
    let salt_vec = decode_hex(&envelope.salt)
        .map_err(|e| format!("the snapshot's salt is not valid hex: {e}"))?;
    let salt: [u8; SALT_LEN] = salt_vec
        .try_into()
        .map_err(|_| format!("the snapshot's salt must be {SALT_LEN} bytes"))?;
    let nonce_vec = decode_hex(&envelope.nonce)
        .map_err(|e| format!("the snapshot's nonce is not valid hex: {e}"))?;
    let nonce_bytes: [u8; NONCE_LEN] = nonce_vec
        .try_into()
        .map_err(|_| format!("the snapshot's nonce must be {NONCE_LEN} bytes"))?;
    let mut ciphertext = decode_hex(&envelope.ciphertext)
        .map_err(|e| format!("the snapshot's ciphertext is not valid hex: {e}"))?;
    if ciphertext.len() < aead::CHACHA20_POLY1305.tag_len() {
        return Err("the snapshot's ciphertext is truncated".into());
    }

    let aead_key = derive_aead_key(key, &salt)?;
    let aad = snapshot_aad(
        &envelope.format,
        envelope.version,
        &envelope.manifest_digest,
    );
    let plaintext = aead_key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce_bytes),
            aead::Aad::from(aad),
            &mut ciphertext,
        )
        .map_err(|_| "snapshot authentication failed: wrong key or tampered data".to_owned())?
        .to_vec();
    if plaintext.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let manifest = build_manifest(&plaintext)?;
    let computed = manifest_digest(&manifest)?;
    if computed != envelope.manifest_digest {
        return Err("snapshot manifest digest does not match decrypted payload".into());
    }
    Ok((plaintext, envelope.manifest_digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::routines::{Frequency, Weekday};

    fn sample_key() -> [u8; SYNC_KEY_LEN] {
        std::array::from_fn(|i| (i as u8).wrapping_mul(11).wrapping_add(7))
    }

    fn flip_first_hex_nibble(hex: &str) -> String {
        let mut bytes = hex.as_bytes().to_vec();
        bytes[0] = if bytes[0] == b'0' { b'1' } else { b'0' };
        String::from_utf8(bytes).unwrap()
    }

    fn sample_bot_file() -> BotFile {
        BotFile {
            format: FORMAT.into(),
            version: VERSION,
            name: "Ada".into(),
            instructions: "Be direct and check every fact.".into(),
            avatar: "A".into(),
            color: "#3b82f6".into(),
            skills: vec![
                FileSkill {
                    name: "summarize".into(),
                    files: vec![
                        SkillFile {
                            path: "SKILL.md".into(),
                            text: "---\nname: summarize\ndescription: Shorten notes\n---\n".into(),
                            runnable: false,
                        },
                        SkillFile {
                            path: "scripts/run.sh".into(),
                            text: "#!/bin/sh\necho ok\n".into(),
                            runnable: true,
                        },
                    ],
                },
                FileSkill {
                    name: "draft".into(),
                    files: vec![SkillFile {
                        path: "SKILL.md".into(),
                        text: "---\nname: draft\ndescription: Draft replies\n---\n".into(),
                        runnable: false,
                    }],
                },
            ],
            routines: vec![
                FileRoutine {
                    name: "morning".into(),
                    prompt: "Review open tasks.".into(),
                    schedule: Some(Schedule {
                        frequency: Frequency::Weekly,
                        interval: 1,
                        days_of_week: vec![Weekday::Mon, Weekday::Wed],
                        month_day: None,
                        month: None,
                        time: "09:00".into(),
                        timezone: Some("UTC".into()),
                        run_at_ms: None,
                    }),
                    webhook: false,
                    chat: true,
                    active_hours: None,
                    cooldown_secs: None,
                    dedupe_history: None,
                },
                FileRoutine {
                    name: "triage".into(),
                    prompt: "Sort incoming items.".into(),
                    schedule: None,
                    webhook: true,
                    chat: false,
                    active_hours: None,
                    cooldown_secs: None,
                    dedupe_history: None,
                },
            ],
            notes: vec![
                FileText {
                    name: "alpha".into(),
                    text: "First note body.".into(),
                },
                FileText {
                    name: "beta".into(),
                    text: "Second note body.".into(),
                },
            ],
            connectors: vec![
                FileConnector {
                    name: "docs".into(),
                    address: Address::Http {
                        url: "https://mcp.example.com/v1".into(),
                    },
                    oauth: true,
                    client_id: Some("client-docs".into()),
                },
                FileConnector {
                    name: "local".into(),
                    address: Address::Stdio {
                        command: "/usr/bin/env".into(),
                        args: vec!["tool".into()],
                    },
                    oauth: false,
                    client_id: None,
                },
            ],
        }
    }

    #[test]
    fn an_address_loses_what_could_be_a_key() {
        assert_eq!(
            plain_url("https://me:pw@host.example:8443/mcp/v1?key=abc#x"),
            "https://host.example:8443/mcp/v1"
        );
        assert_eq!(plain_url("http://127.0.0.1:9"), "http://127.0.0.1:9");
    }

    #[test]
    fn a_taken_name_gets_the_next_free_number_within_the_limit() {
        let taken = ["ada".to_owned(), "ada 2".to_owned()];
        assert_eq!(free_name("Ada", &taken), "Ada 3");
        assert_eq!(free_name("Bea", &taken), "Bea");
        let long = "x".repeat(80);
        let name = free_name(&long, std::slice::from_ref(&long));
        assert_eq!(name.chars().count(), 80);
        assert!(name.ends_with(" 2"));
    }

    #[test]
    fn a_bot_exported_twice_in_one_millisecond_gets_two_files() {
        let dir = std::env::temp_dir().join(format!("bate-export-{}", sys::random_hex(4)));
        fs::create_dir(&dir).unwrap();
        let first = write_new(&dir, "b1", 7, b"one").unwrap();
        let second = write_new(&dir, "b1", 7, b"two").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn encrypted_snapshot_round_trips_and_is_semantically_secure() {
        let key = sample_key();
        let plaintext = serde_json::to_vec(&sample_bot_file()).unwrap();
        let expected_digest = manifest_digest(&build_manifest(&plaintext).unwrap()).unwrap();

        let sealed_a = seal_snapshot(&plaintext, &key).unwrap();
        let sealed_b = seal_snapshot(&plaintext, &key).unwrap();

        let env_a: EncryptedBotSnapshot = serde_json::from_slice(&sealed_a).unwrap();
        let env_b: EncryptedBotSnapshot = serde_json::from_slice(&sealed_b).unwrap();

        assert_eq!(env_a.format, ENC_FORMAT);
        assert_eq!(env_a.version, ENC_VERSION);
        assert_eq!(env_a.manifest_digest, expected_digest);
        assert_eq!(env_b.manifest_digest, expected_digest);
        assert_eq!(env_a.salt.len(), SALT_LEN * 2);
        assert_eq!(env_a.nonce.len(), NONCE_LEN * 2);
        assert_ne!(env_a.salt, env_b.salt);
        assert_ne!(env_a.nonce, env_b.nonce);
        assert_ne!(env_a.ciphertext, env_b.ciphertext);

        let (opened_a, digest_a) = open_snapshot(&sealed_a, &key).unwrap();
        let (opened_b, digest_b) = open_snapshot(&sealed_b, &key).unwrap();
        assert_eq!(opened_a, plaintext);
        assert_eq!(opened_b, plaintext);
        assert_eq!(digest_a, expected_digest);
        assert_eq!(digest_b, expected_digest);
    }

    #[test]
    fn encrypted_snapshot_rejects_tampering_and_wrong_key() {
        let key = sample_key();
        let plaintext = serde_json::to_vec(&sample_bot_file()).unwrap();
        let sealed = seal_snapshot(&plaintext, &key).unwrap();
        let base: EncryptedBotSnapshot = serde_json::from_slice(&sealed).unwrap();

        // Wrong key.
        let mut wrong_key = key;
        wrong_key[0] ^= 0x01;
        assert!(open_snapshot(&sealed, &wrong_key).is_err());

        // Flipped bit in ciphertext.
        let mut bad_ct = base.clone();
        bad_ct.ciphertext = flip_first_hex_nibble(&bad_ct.ciphertext);
        assert!(open_snapshot(&serde_json::to_vec(&bad_ct).unwrap(), &key).is_err());

        // Flipped bit in nonce.
        let mut bad_nonce = base.clone();
        bad_nonce.nonce = flip_first_hex_nibble(&bad_nonce.nonce);
        assert!(open_snapshot(&serde_json::to_vec(&bad_nonce).unwrap(), &key).is_err());

        // Flipped bit in salt.
        let mut bad_salt = base.clone();
        bad_salt.salt = flip_first_hex_nibble(&bad_salt.salt);
        assert!(open_snapshot(&serde_json::to_vec(&bad_salt).unwrap(), &key).is_err());

        // Modified manifestDigest (AAD mismatch).
        let mut bad_aad = base.clone();
        bad_aad.manifest_digest = flip_first_hex_nibble(&bad_aad.manifest_digest);
        assert!(open_snapshot(&serde_json::to_vec(&bad_aad).unwrap(), &key).is_err());

        // Modified version.
        let mut bad_ver = base.clone();
        bad_ver.version = ENC_VERSION + 1;
        assert!(open_snapshot(&serde_json::to_vec(&bad_ver).unwrap(), &key).is_err());

        // Modified format.
        let mut bad_fmt = base;
        bad_fmt.format = FORMAT.into();
        assert!(open_snapshot(&serde_json::to_vec(&bad_fmt).unwrap(), &key).is_err());

        // Extra unknown field rejected by deny_unknown_fields.
        let mut with_extra: Value = serde_json::from_slice(&sealed).unwrap();
        with_extra["extra"] = json!(true);
        assert!(open_snapshot(&serde_json::to_vec(&with_extra).unwrap(), &key).is_err());
    }

    #[test]
    fn encrypted_snapshot_rejects_oversize_inputs_before_parsing() {
        let key = sample_key();
        let huge = vec![b'x'; MAX_BYTES as usize + 1];
        assert_eq!(open_snapshot(&huge, &key).unwrap_err(), too_big());
        assert_eq!(seal_snapshot(&huge, &key).unwrap_err(), too_big());
        assert_eq!(build_manifest(&huge).unwrap_err(), too_big());
    }

    #[test]
    fn delta_manifest_is_deterministic_across_reordering_and_strips_url_credentials() {
        let bot_a = sample_bot_file();
        let mut bot_b = sample_bot_file();
        bot_b.skills.reverse();
        for skill in &mut bot_b.skills {
            skill.files.reverse();
        }
        bot_b.routines.reverse();
        if let Some(sched) = &mut bot_b.routines[1].schedule {
            sched.days_of_week.reverse();
        }
        bot_b.notes.reverse();
        bot_b.connectors.reverse();
        // Credentials in an HTTP URL must normalize to the plain address in the manifest.
        bot_b.connectors[1].address = Address::Http {
            url: "https://me:pw@mcp.example.com/v1?q=1#frag".into(),
        };

        let manifest_a = build_manifest(&serde_json::to_vec(&bot_a).unwrap()).unwrap();
        let manifest_b = build_manifest(&serde_json::to_vec(&bot_b).unwrap()).unwrap();
        assert_eq!(manifest_a, manifest_b);
        assert_eq!(
            manifest_digest(&manifest_a).unwrap(),
            manifest_digest(&manifest_b).unwrap()
        );
        assert!(diff_manifests(&manifest_a, &manifest_b).is_empty());
        assert_eq!(manifest_a.profile.len(), 64);
        assert_eq!(manifest_a.skills.len(), 2);
        assert_eq!(manifest_a.routines.len(), 2);
        assert_eq!(manifest_a.notes.len(), 2);
        assert_eq!(manifest_a.connectors.len(), 2);
    }

    #[test]
    fn delta_manifest_diff_reports_added_changed_and_removed_items() {
        let old_bot = sample_bot_file();
        let mut new_bot = sample_bot_file();

        // Profile change.
        new_bot.instructions.push_str(" Keep answers concise.");

        // Skills: change `summarize`, remove `draft`, add `verify`.
        new_bot.skills[0].files[0].text.push_str("Extra line.\n");
        new_bot.skills.remove(1);
        new_bot.skills.push(FileSkill {
            name: "verify".into(),
            files: vec![SkillFile {
                path: "SKILL.md".into(),
                text: "---\nname: verify\ndescription: Verify output\n---\n".into(),
                runnable: false,
            }],
        });

        // Routines: change `morning`, remove `triage`, add `evening`.
        new_bot.routines[0].prompt = "Review urgent tasks.".into();
        new_bot.routines.remove(1);
        new_bot.routines.push(FileRoutine {
            name: "evening".into(),
            prompt: "Wrap up the day.".into(),
            schedule: None,
            webhook: false,
            chat: true,
            active_hours: None,
            cooldown_secs: None,
            dedupe_history: None,
        });

        // Notes: change `alpha`, remove `beta`, add `gamma`.
        new_bot.notes[0].text = "Updated first note.".into();
        new_bot.notes.remove(1);
        new_bot.notes.push(FileText {
            name: "gamma".into(),
            text: "Third note body.".into(),
        });

        // Connectors: change `docs`, remove `local`, add `calendar`.
        new_bot.connectors[0].oauth = false;
        new_bot.connectors.remove(1);
        new_bot.connectors.push(FileConnector {
            name: "calendar".into(),
            address: Address::Http {
                url: "https://cal.example.com/mcp".into(),
            },
            oauth: true,
            client_id: None,
        });

        let old_manifest = build_manifest(&serde_json::to_vec(&old_bot).unwrap()).unwrap();
        let new_manifest = build_manifest(&serde_json::to_vec(&new_bot).unwrap()).unwrap();
        let diff = diff_manifests(&old_manifest, &new_manifest);

        assert!(!diff.is_empty());
        assert!(diff.profile_changed);

        assert!(!diff.skills.is_empty());
        assert_eq!(diff.skills.added, ["verify"]);
        assert_eq!(diff.skills.changed, ["summarize"]);
        assert_eq!(diff.skills.removed, ["draft"]);

        assert!(!diff.routines.is_empty());
        assert_eq!(diff.routines.added, ["evening"]);
        assert_eq!(diff.routines.changed, ["morning"]);
        assert_eq!(diff.routines.removed, ["triage"]);

        assert!(!diff.notes.is_empty());
        assert_eq!(diff.notes.added, ["gamma"]);
        assert_eq!(diff.notes.changed, ["alpha"]);
        assert_eq!(diff.notes.removed, ["beta"]);

        assert!(!diff.connectors.is_empty());
        assert_eq!(diff.connectors.added, ["calendar"]);
        assert_eq!(diff.connectors.changed, ["docs"]);
        assert_eq!(diff.connectors.removed, ["local"]);
    }
}
