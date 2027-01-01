//! A skill from a link to GitHub: a repository, a folder in one, or its `SKILL.md`. The link is
//! settled to one commit, the files of that commit are downloaded into the service's own staging
//! folder within the limits of every skill, and what the person is shown has a hash that an
//! install must match. Only GitHub's own hosts are asked, without an account.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use proto::skills::{FILE, Skill};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::download;
use crate::skills::{self, SKILL, StageDir};
use crate::sys::log;
use crate::workplaces::Refusal;

const API: &str = "https://api.github.com";
const FILES: &str = "https://raw.githubusercontent.com";

const MAX_LINK: usize = 2000;
/// Most parts of a link read as the name of a branch or tag, which may hold slashes.
const MAX_REF_PARTS: usize = 8;
/// Most bytes of a repository's list of files.
const MAX_LIST: u64 = 16 << 20;
/// Most bytes of an answer that is read for one word.
const MAX_SMALL: u64 = 1 << 20;
/// Most entries of a list kept for the next question about the same commit.
const MAX_KEPT: usize = 20_000;
/// Most skills of a repository offered to choose from.
const MAX_CHOICES: usize = 200;
/// Most bytes of text shown, of one file and of all.
const MAX_SHOWN_FILE: usize = 1 << 20;
const MAX_SHOWN: usize = 8 << 20;
/// How long one answer may take, and all of them together.
const ONE: Duration = Duration::from_secs(300);
const ALL: Duration = Duration::from_secs(600);

/// Where a skill comes from: `owner/name`, the folder in it (empty: the whole repository), and the
/// full id of the commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
    pub repository: String,
    pub folder: String,
    pub commit: String,
}

impl Source {
    /// The source a window names, checked: each part goes into an address.
    pub fn new(repository: &str, folder: &str, commit: &str) -> Result<Source, String> {
        let named = repository
            .split_once('/')
            .is_some_and(|(owner, name)| is_name(owner) && is_name(name));
        if !named {
            return Err("`repository` must be `owner/name`".into());
        }
        if !folder.is_empty() && !is_path(folder) {
            return Err("`folder` must be a path in the repository".into());
        }
        if !is_commit(commit) {
            return Err("`commit` must be the full id of a commit".into());
        }
        Ok(Source {
            repository: repository.to_owned(),
            folder: folder.to_owned(),
            commit: commit.to_owned(),
        })
    }

    fn shown(&self) -> String {
        if self.folder.is_empty() {
            self.repository.clone()
        } else {
            format!("{}/{}", self.repository, self.folder)
        }
    }
}

fn is_name(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_path(s: &str) -> bool {
    s.len() <= 1024
        && s.split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control))
}

fn is_commit(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A link as it is written. What follows `/tree/` or `/blob/` is a branch, tag or commit and then
/// a path, and only GitHub knows where the one ends.
#[derive(Debug, PartialEq)]
struct Link {
    repository: String,
    rest: Vec<String>,
    /// It is a link to a `SKILL.md`, so to that folder's skill and no other.
    file: bool,
}

const NOT_GITHUB: &str = "Paste a link that starts with https://github.com/";

fn parse_link(link: &str) -> Result<Link, String> {
    let link = link.trim();
    if link.len() > MAX_LINK || link.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(NOT_GITHUB.into());
    }
    let (scheme, rest) = link.split_once("://").ok_or(NOT_GITHUB)?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    // Compared whole: a name with a port or a user in it is another address.
    if !scheme.eq_ignore_ascii_case("https")
        || !["github.com", "www.github.com"]
            .iter()
            .any(|h| host.eq_ignore_ascii_case(h))
    {
        return Err(NOT_GITHUB.into());
    }
    let mut parts = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let part = decoded(part)
            .filter(|p| is_path(p) && !p.contains('/'))
            .ok_or("This link has a part that cannot be read.")?;
        parts.push(part);
    }
    let mut parts = parts.into_iter();
    let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
        return Err("This link names no repository.".into());
    };
    let name = name.strip_suffix(".git").unwrap_or(&name);
    if !is_name(&owner) || !is_name(name) {
        return Err("This link names no repository.".into());
    }
    let kind = parts.next();
    let mut rest: Vec<String> = parts.collect();
    let file = match kind.as_deref() {
        None => false,
        Some("tree") if !rest.is_empty() => false,
        Some("blob") if rest.len() > 1 && rest.last().is_some_and(|l| l == FILE) => {
            rest.pop();
            true
        }
        Some(_) => {
            return Err(format!(
                "Paste the link of a repository, of a folder in it, or of a {FILE}."
            ));
        }
    };
    Ok(Link {
        repository: format!("{owner}/{name}"),
        rest,
        file,
    })
}

/// `part` with its `%XX` read.
fn decoded(part: &str) -> Option<String> {
    let mut out = Vec::with_capacity(part.len());
    let mut bytes = part.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || (bytes.next()? as char).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            out.push((high * 16 + low) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// `path` as part of an address.
fn encoded(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One entry of a commit, with its whole path in the repository.
#[derive(Clone, Deserialize)]
struct Entry {
    path: String,
    mode: String,
    #[serde(default)]
    size: u64,
}

impl Entry {
    fn is_folder(&self) -> bool {
        self.mode == "040000"
    }

    fn is_file(&self) -> bool {
        matches!(self.mode.as_str(), "100644" | "100755")
    }

    /// Its path in `folder`, when it is in there.
    fn inside<'a>(&'a self, folder: &str) -> Option<&'a str> {
        if folder.is_empty() {
            return Some(&self.path);
        }
        self.path.strip_prefix(folder)?.strip_prefix('/')
    }
}

#[derive(Deserialize)]
struct Listed {
    tree: Vec<Entry>,
    #[serde(default)]
    truncated: bool,
}

/// What is in one commit, or in the folder `under` of it when the whole is too much for one list.
struct Tree {
    repository: String,
    commit: String,
    under: String,
    entries: Vec<Entry>,
}

/// The last list read: a look, a choice and an install each need it, and GitHub answers only so
/// many questions an hour. What a commit holds does not change; its files are always read anew.
static LAST: Mutex<Option<Arc<Tree>>> = Mutex::new(None);

struct GitHub {
    agent: download::Agent,
    api: String,
    files: String,
    until: Instant,
}

fn failed(words: impl Into<String>) -> Refusal {
    ("link_failed", words.into())
}

fn unreadable(e: String) -> Refusal {
    log!("a skill from a link: {e}");
    if e.contains(download::ELSEWHERE) {
        failed("The link leads to another address than GitHub's, so nothing was read.")
    } else {
        failed("GitHub could not be read. Check the connection and try again.")
    }
}

/// Why GitHub does not answer now: its limit for those without an account.
fn limit(response: &download::Response) -> Option<Refusal> {
    let header = |name: &str| {
        let value = response.headers().get(name)?.to_str().ok()?;
        value.parse::<u64>().ok()
    };
    let used_up = header("x-ratelimit-remaining") == Some(0);
    let wait = header("retry-after");
    let status = response.status().as_u16();
    if status != 429 && !(status == 403 && (used_up || wait.is_some())) {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let seconds = wait.or_else(|| {
        used_up
            .then(|| header("x-ratelimit-reset"))
            .flatten()
            .map(|at| at.saturating_sub(now))
    });
    let again = match seconds.map(|s| s.div_ceil(60).clamp(1, 24 * 60)) {
        Some(1) => "in a minute".to_owned(),
        Some(n) => format!("in {n} minutes"),
        None => "later".to_owned(),
    };
    Some(failed(format!(
        "GitHub's free limit is used up for now. Try again {again}."
    )))
}

impl GitHub {
    fn new() -> GitHub {
        // A stand-in for tests: then it alone is asked.
        let (api, files) = match std::env::var("BATE_GITHUB") {
            Ok(base) if !base.is_empty() => (format!("{base}/api"), format!("{base}/raw")),
            _ => (API.to_owned(), FILES.to_owned()),
        };
        let hosts = [&api, &files]
            .iter()
            .filter_map(|base| base.split('/').nth(2).map(str::to_owned))
            .collect();
        GitHub {
            agent: download::agent(3, ONE).only(hosts),
            api,
            files,
            until: Instant::now() + ALL,
        }
    }

    fn get(&self, url: &str, accept: Option<&str>) -> Result<(u16, download::Response), Refusal> {
        if Instant::now() > self.until {
            return Err(failed("GitHub took too long to answer. Try again."));
        }
        let response = download::get(&self.agent, url, accept).map_err(unreadable)?;
        match limit(&response) {
            Some(refusal) => Err(refusal),
            None => Ok((response.status().as_u16(), response)),
        }
    }

    /// The commit `name` (a branch, a tag, a commit, or `HEAD`) stands for; none when the
    /// repository has nothing of that name.
    fn commit(&self, repository: &str, name: &str) -> Result<Option<String>, Refusal> {
        let url = format!("{}/repos/{repository}/commits/{}", self.api, encoded(name));
        let (status, response) = self.get(&url, Some("application/vnd.github.sha"))?;
        match status {
            200 => {
                let body = download::read(response, 200).map_err(unreadable)?;
                let commit = String::from_utf8_lossy(&body).trim().to_owned();
                if is_commit(&commit) {
                    Ok(Some(commit))
                } else {
                    Err(unreadable(format!("{url} did not answer with a commit")))
                }
            }
            422 => Ok(None),
            404 => Err((
                "invalid_link",
                format!("GitHub has no public repository {repository}."),
            )),
            409 => Err(none_in(repository)),
            _ => Err(unreadable(format!("{url} answered {status}"))),
        }
    }

    /// Whether `commit`, which the link calls `name`, is known to be the repository's own. GitHub
    /// answers for a commit of anyone's copy (a fork, a pull request) under the name of the
    /// repository it was copied from, and has many ways to write one, so only the main branch and
    /// what is a branch or tag there by this very name count. A question that fails counts as no.
    fn is_own(&self, repository: &str, name: &str, commit: &str) -> bool {
        let repo = format!("{}/repos/{repository}", self.api);
        let answer = |url: String| {
            let (status, response) = self.get(&url, Some("application/vnd.github+json")).ok()?;
            let body = (status == 200).then(|| download::read(response, MAX_SMALL).ok())??;
            serde_json::from_slice::<Value>(&body).ok()
        };
        answer(format!("{repo}/compare/HEAD...{commit}?per_page=1"))
            .is_some_and(|v| matches!(v["status"].as_str(), Some("identical" | "behind")))
            || ["heads", "tags"].iter().any(|kind| {
                answer(format!("{repo}/git/ref/{kind}/{}", encoded(name)))
                    .is_some_and(|v| v["ref"] == format!("refs/{kind}/{name}"))
            })
    }

    /// The commit of `link` and the folder it names, and whether that commit is the repository's own.
    fn settle(&self, link: &Link) -> Result<(Source, bool), Refusal> {
        let source = |commit: String, folder: &[String]| {
            Source::new(&link.repository, &folder.join("/"), &commit)
                .map_err(|e| ("invalid_link", e))
        };
        if link.rest.is_empty() {
            return match self.commit(&link.repository, "HEAD")? {
                Some(commit) => Ok((source(commit, &[])?, true)),
                None => Err(none_in(&link.repository)),
            };
        }
        for n in 1..=link.rest.len().min(MAX_REF_PARTS) {
            let name = link.rest[..n].join("/");
            if let Some(commit) = self.commit(&link.repository, &name)? {
                let own = self.is_own(&link.repository, &name, &commit);
                return Ok((source(commit, &link.rest[n..])?, own));
            }
        }
        Err((
            "invalid_link",
            format!(
                "{} has no branch, tag or commit of the name in this link.",
                link.repository
            ),
        ))
    }

    fn list(&self, repository: &str, of: &str) -> Result<Option<Listed>, Refusal> {
        let url = format!(
            "{}/repos/{repository}/git/trees/{}?recursive=1",
            self.api,
            of.split_once(':')
                .map_or(of.to_owned(), |(commit, folder)| {
                    format!("{commit}:{}", encoded(folder))
                })
        );
        let (status, response) = self.get(&url, Some("application/vnd.github+json"))?;
        match status {
            200 => {
                let body = download::read(response, MAX_LIST).map_err(unreadable)?;
                serde_json::from_slice(&body)
                    .map(Some)
                    .map_err(|e| unreadable(format!("{url}: {e}")))
            }
            404 | 409 => Ok(None),
            _ => Err(unreadable(format!("{url} answered {status}"))),
        }
    }

    /// What `source`'s commit holds, at least in its folder.
    fn tree(&self, source: &Source) -> Result<Arc<Tree>, Refusal> {
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(tree) = last.filter(|t| {
            t.repository == source.repository
                && t.commit == source.commit
                && is_under(&source.folder, &t.under)
        }) {
            return Ok(tree);
        }
        let nothing = || none_in(&source.shown());
        let mut under = String::new();
        let mut listed = self
            .list(&source.repository, &source.commit)?
            .ok_or_else(nothing)?;
        if listed.truncated {
            if source.folder.is_empty() {
                return Err((
                    "invalid_link",
                    "This repository is too large to look through. Paste the link of the skill's own folder.".into(),
                ));
            }
            under = source.folder.clone();
            listed = self
                .list(&source.repository, &format!("{}:{under}", source.commit))?
                .ok_or_else(nothing)?;
            if listed.truncated {
                return Err(too_much());
            }
            for entry in &mut listed.tree {
                entry.path = format!("{under}/{}", entry.path);
            }
        }
        let tree = Arc::new(Tree {
            repository: source.repository.clone(),
            commit: source.commit.clone(),
            under,
            entries: listed.tree,
        });
        if tree.entries.len() <= MAX_KEPT {
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(tree.clone());
        }
        Ok(tree)
    }

    /// Downloads the skill of `source` into a folder of its own, and says what its files are.
    fn fetch(&self, source: &Source) -> Result<Fetched, Refusal> {
        let wrong = |words: String| ("invalid_skill", words);
        let tree = self.tree(source)?;
        let mut entries: Vec<(&str, &Entry)> = tree
            .entries
            .iter()
            .filter_map(|e| Some((e.inside(&source.folder)?, e)))
            .collect();
        entries.sort_by_key(|(path, _)| *path);
        let asked = entries
            .iter()
            .fold(0u64, |n, (_, e)| n.saturating_add(e.size));
        if entries.len() > SKILL.files || asked > SKILL.bytes {
            return Err(too_much());
        }
        // A Mac keeps `A` and `a` in one file: the one would take the other's place.
        let mut names = HashSet::new();
        for (path, entry) in &entries {
            if !entry.is_file() && !entry.is_folder() {
                return Err(wrong(format!(
                    "{path} is a link to something else. A skill may hold only files and folders."
                )));
            }
            if !is_path(path) || path.split('/').count() > SKILL.depth {
                return Err(wrong(format!(
                    "{path:?} is not a place a skill's file may be."
                )));
            }
            if !names.insert(path.to_lowercase()) {
                return Err(wrong(format!(
                    "Two of its files have the same name: {path}"
                )));
            }
        }
        let io = |e: std::io::Error| ("internal", format!("cannot keep the download: {e}"));
        let scratch = StageDir::new(None).map_err(io)?;
        let root = scratch.path().join("skill");
        fs::create_dir(&root).map_err(io)?;
        let (mut hash, mut files, mut total) = (Context::new(&SHA256), Vec::new(), 0u64);
        for (path, entry) in entries {
            let to = root.join(path);
            if entry.is_folder() {
                fs::create_dir_all(&to).map_err(io)?;
                continue;
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(io)?;
            }
            if fs::symlink_metadata(&to).is_ok() {
                return Err(wrong(format!(
                    "Two of its files have the same name: {path}"
                )));
            }
            let url = format!(
                "{}/{}/{}/{}",
                self.files,
                source.repository,
                source.commit,
                encoded(&entry.path)
            );
            let (status, response) = self.get(&url, None)?;
            if status != 200 {
                return Err(unreadable(format!("{url} answered {status}")));
            }
            let got =
                download::save(response, SKILL.bytes - total, &to, |_| ()).map_err(unreadable)?;
            total += got.size;
            let runnable = entry.mode == "100755";
            let mode = if runnable { 0o755 } else { 0o644 };
            fs::set_permissions(&to, fs::Permissions::from_mode(mode)).map_err(io)?;
            // No name holds a zero byte or a line's end.
            hash.update(format!("{path}\0{mode:o} {} {}\n", got.size, got.sha256).as_bytes());
            files.push(File {
                path: path.to_owned(),
                size: got.size,
                runnable,
            });
        }
        Ok(Fetched {
            root,
            _scratch: scratch,
            sha256: download::hex(hash.finish().as_ref()),
            files,
        })
    }
}

fn is_under(folder: &str, top: &str) -> bool {
    top.is_empty()
        || folder
            .strip_prefix(top)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn none_in(place: &str) -> Refusal {
    (
        "invalid_skill",
        format!("There is no skill in {place}: it has no {FILE}."),
    )
}

fn too_much() -> Refusal {
    (
        "invalid_skill",
        format!(
            "This is too much for one skill: it may have {} files and folders, and {} MB.",
            SKILL.files,
            SKILL.bytes >> 20
        ),
    )
}

struct File {
    path: String,
    size: u64,
    runnable: bool,
}

/// A skill's files in the staging folder; they go with it.
struct Fetched {
    root: PathBuf,
    _scratch: StageDir,
    /// Of every path, mode, size and content.
    sha256: String,
    files: Vec<File>,
}

/// What is at `link`: one skill with all its files, or the skills to choose from.
pub fn look(link: &str) -> Result<Value, Refusal> {
    let link = parse_link(link).map_err(|e| ("invalid_link", e))?;
    let github = GitHub::new();
    let (source, own) = github.settle(&link)?;
    let mut found = find(&github, &link, source)?;
    if !own {
        found["unverified"] = json!(true);
    }
    Ok(found)
}

fn find(github: &GitHub, link: &Link, source: Source) -> Result<Value, Refusal> {
    let tree = github.tree(&source)?;
    let mut folders: Vec<&str> = tree
        .entries
        .iter()
        .filter(|e| e.is_file())
        .filter_map(|e| match e.path.rsplit_once('/') {
            Some((folder, FILE)) => Some(folder),
            None if e.path == FILE => Some(""),
            _ => None,
        })
        .filter(|folder| is_under(folder, &source.folder))
        .collect();
    folders.sort_unstable();
    let itself = folders.contains(&source.folder.as_str());
    if itself && (link.file || !source.folder.is_empty()) {
        return show(github, source);
    }
    match folders[..] {
        _ if link.file => Err(none_in(&source.shown())),
        [] => Err(none_in(&source.shown())),
        [folder] => {
            let folder = folder.to_owned();
            show(github, Source { folder, ..source })
        }
        _ => {
            let choices: Vec<Value> = folders
                .iter()
                .take(MAX_CHOICES)
                .map(|folder| json!({"folder": folder}))
                .collect();
            let mut found = json!({"source": source, "choices": choices});
            if folders.len() > MAX_CHOICES {
                found["more"] = json!(true);
            }
            Ok(found)
        }
    }
}

/// The skill of `source`, one of those a look found.
pub fn look_at(source: Source) -> Result<Value, Refusal> {
    show(&GitHub::new(), source)
}

fn show(github: &GitHub, source: Source) -> Result<Value, Refusal> {
    let fetched = github.fetch(&source)?;
    let preview = skills::preview(&fetched.root).map_err(|e| ("invalid_skill", e))?;
    let mut left = MAX_SHOWN;
    let mut files = Vec::new();
    // What the bot reads first comes first.
    let (first, rest): (Vec<&File>, _) = fetched.files.iter().partition(|f| f.path == FILE);
    for file in first.into_iter().chain(rest) {
        let mut shown = json!({"path": file.path, "size": file.size});
        if file.runnable {
            shown["runnable"] = json!(true);
        }
        let bytes = fs::read(fetched.root.join(&file.path))
            .map_err(|e| ("internal", format!("cannot read the download: {e}")))?;
        if let Some(text) = text_of(&bytes) {
            let kept = text.floor_char_boundary(MAX_SHOWN_FILE.min(left));
            left -= kept;
            shown["text"] = json!(&text[..kept]);
            if kept < text.len() {
                shown["cut"] = json!(true);
            }
        }
        files.push(shown);
    }
    let mut found = json!({
        "source": source,
        "skill": preview.skill,
        "entries": preview.entries,
        "bytes": preview.bytes,
        "sha256": fetched.sha256,
        "files": files,
    });
    if !preview.safety_warnings.is_empty() {
        found["safetyWarnings"] = json!(preview.safety_warnings);
    }
    Ok(found)
}

fn text_of(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|t| !t.contains('\0'))
}

/// A skill that is downloaded, checked and the same as was shown, not in any bot yet.
pub struct Ready {
    pub skill: Skill,
    pub source: Source,
    fetched: Fetched,
}

impl Ready {
    /// Its folder, to be moved in.
    pub fn folder(&self) -> &std::path::Path {
        &self.fetched.root
    }
}

/// Downloads the skill of `source` again. `shown` is the hash of what the person was shown.
pub fn ready(source: Source, shown: &str) -> Result<Ready, Refusal> {
    let fetched = GitHub::new().fetch(&source)?;
    if fetched.sha256 != shown {
        return Err((
            "skill_changed",
            "The files are not the ones you were shown, so nothing was installed. Look at the link again.".into(),
        ));
    }
    let preview = skills::preview(&fetched.root).map_err(|e| ("invalid_skill", e))?;
    Ok(Ready {
        skill: preview.skill,
        source,
        fetched,
    })
}
