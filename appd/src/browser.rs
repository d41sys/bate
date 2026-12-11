//! A web browser per bot: an installed Chrome (or Chromium) with a profile of the bot's own,
//! in its own window, which the service drives over the DevTools protocol. The bot asks for
//! actions through its engine (`browser` events); only those few actions exist, so nothing
//! the bot runs reaches the browser any other way. The user may click or type in the window:
//! that takes the browser over, and the bot's next action waits until the user hands it back.

use crate::core::Msg;
use crate::sys::now_ms;
use serde_json::{Map, Value, json};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Default browser idle hibernation timeout: 10 minutes. Override via `BATE_IDLE_HIBERNATE_MS`
/// in tests.
pub const DEFAULT_IDLE_HIBERNATE_MS: u64 = 10 * 60 * 1000;

/// Returns the effective idle hibernation timeout (from `BATE_IDLE_HIBERNATE_MS` if set).
pub fn idle_hibernate_duration() -> Duration {
    std::env::var("BATE_IDLE_HIBERNATE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms >= 50)
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_millis(DEFAULT_IDLE_HIBERNATE_MS))
}

/// Validates a named browser sub-profile (`default`, `work`, `ephemeral`, or plain 1..=32 char id).
pub fn profile_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Resolves the Chrome `--user-data-dir` path for `(bot, profile_name)` under `browsers/`.
/// `"default"` maps to `browsers/<bot>` for backwards compatibility.
pub fn profile_dir(base_dir: &Path, bot: &str, profile_name: &str) -> PathBuf {
    if profile_name.is_empty() || profile_name == "default" {
        base_dir.join(bot)
    } else {
        base_dir.join(format!("{bot}--{profile_name}"))
    }
}

/// How long Chrome may take over one DevTools call.
const CALL: Duration = Duration::from_secs(30);
/// How long a page may take to load after an action.
const LOAD_MS: u64 = 15_000;
/// The keys `press` knows: the name the bot gives, the key's virtual code, and the text it types.
static KEYS: [(&str, u32, &str); 10] = [
    ("Enter", 13, "\r"),
    ("Tab", 9, ""),
    ("Escape", 27, ""),
    ("Backspace", 8, ""),
    ("ArrowLeft", 37, ""),
    ("ArrowUp", 38, ""),
    ("ArrowRight", 39, ""),
    ("ArrowDown", 40, ""),
    ("PageUp", 33, ""),
    ("PageDown", 34, ""),
];
/// Most characters of a page's text the bot is given.
const MAX_TEXT: usize = 20_000;
/// Most elements listed.
const MAX_ELEMENTS: usize = 200;
/// Most characters typed in one action.
const MAX_TYPED: usize = 10_000;
/// Most bytes of one message from Chrome.
const MAX_MESSAGE: usize = 64 << 20;
/// Most recorded user actions kept in one browser recording session.
const MAX_RECORDED_STEPS: usize = 100;
/// The name under which the page tells the service that the user clicked or typed.
const BINDING: &str = "bateUser";
/// The page's isolated world, where the page's own scripts cannot see or call the binding.
const WORLD: &str = "bate";
/// Runs in the isolated world of every page: input that a person made (not a script) is
/// the user taking over, and while a skill recording is active, structured steps are sent
/// over the same isolated-world binding. Password fields never have their values read.
const WATCH: &str = r#"(() => {
  if (globalThis.__bateWatched) return;
  globalThis.__bateWatched = true;
  for (const t of ['pointerdown', 'mousedown', 'keydown', 'touchstart']) {
    addEventListener(t, e => { if (e.isTrusted) bateUser(t); }, true);
  }
  const clean = s => String(s || '').trim().replace(/\s+/g, ' ').slice(0, 120);
  const isPw = el => el && el.tagName === 'INPUT' && (el.type === 'password' || el.autocomplete === 'one-time-code');
  const labelOf = el => {
    if (!el) return '';
    if (el.id) {
      const l = document.querySelector(`label[for="${CSS.escape(el.id)}"]`);
      if (l && l.innerText) return clean(l.innerText);
    }
    const wrap = el.closest && el.closest('label');
    if (wrap && wrap.innerText) return clean(wrap.innerText);
    return clean(el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('name')) || (isPw(el) ? '' : el.innerText));
  };
  const selOf = el => {
    if (!el || !el.tagName) return '';
    if (el.id) return '#' + el.id.slice(0, 60);
    const tid = el.getAttribute && el.getAttribute('data-testid');
    if (tid) return `[data-testid="${tid.slice(0, 60)}"]`;
    const name = el.getAttribute && el.getAttribute('name');
    if (name) return `${el.tagName.toLowerCase()}[name="${name.slice(0, 60)}"]`;
    return el.tagName.toLowerCase();
  };
  const roleOf = el => {
    if (!el || !el.tagName) return '';
    const r = el.getAttribute && el.getAttribute('role');
    if (r) return clean(r);
    const tag = el.tagName.toLowerCase();
    if (tag === 'a') return 'link';
    if (tag === 'button') return 'button';
    if (tag === 'select') return 'select';
    if (tag === 'textarea') return 'field';
    if (tag === 'input') return isPw(el) ? 'password' : (el.type || 'field');
    return tag;
  };
  const send = obj => { try { bateUser(JSON.stringify(obj)); } catch (_) {} };
  const noteOpen = () => {
    if (location.protocol === 'http:' || location.protocol === 'https:') {
      send({ kind: 'open', url: location.href.slice(0, 2000), title: clean(document.title) });
    }
  };
  noteOpen();
  addEventListener('hashchange', noteOpen, true);
  addEventListener('popstate', noteOpen, true);
  addEventListener('click', e => {
    if (!e.isTrusted || !(e.target instanceof Element)) return;
    const el = e.target.closest('a,button,input,select,textarea,summary,[role=button],[role=link],label') || e.target;
    send({ kind: 'click', role: roleOf(el), label: labelOf(el), selector: selOf(el), url: location.href.slice(0, 2000) });
  }, true);
  addEventListener('change', e => {
    if (!e.isTrusted || !(e.target instanceof Element)) return;
    const el = e.target;
    if (el.tagName === 'SELECT') {
      const opt = el.selectedOptions && el.selectedOptions[0] ? clean(el.selectedOptions[0].text) : '';
      send({ kind: 'select', role: 'select', label: labelOf(el), selector: selOf(el), value: opt, url: location.href.slice(0, 2000) });
      return;
    }
    if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
      const pw = isPw(el);
      send({ kind: 'type', role: roleOf(el), label: labelOf(el), selector: selOf(el), value: pw ? '' : String(el.value || '').slice(0, 500), password: pw, url: location.href.slice(0, 2000) });
    }
  }, true);
})();"#;

/// One user action captured from the isolated-world `bateUser` binding during a skill recording.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RecordedStep {
    pub kind: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub selector: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub password: bool,
}

/// What a `type` action puts in a field.
#[derive(Debug, PartialEq)]
pub enum Typed {
    Text(String),
    /// The name of a secret of the bot; the service types its value, only on its site.
    Secret(String),
}

/// What the bot may do. Checked here: the engine is the bot's.
#[derive(Debug, PartialEq)]
pub enum Action {
    Open(String),
    Look,
    Click(u32),
    Type {
        element: u32,
        text: Typed,
        submit: bool,
    },
    Back,
    Forward,
    Reload,
    /// One screen up or down.
    Scroll {
        down: bool,
    },
    /// A key, after focusing `element` when one is given.
    Press {
        key: &'static str,
        element: Option<u32>,
    },
    /// The option of a dropdown with this visible text.
    Select {
        element: u32,
        option: String,
    },
    Wait(u64),
    /// Event-driven wait for a CSS selector or visible text substring (1..=10s).
    WaitFor {
        selector: Option<String>,
        text: Option<String>,
        seconds: u64,
    },
    /// Captures a viewport screenshot (optionally with numbered Set-of-Mark overlays).
    Screenshot {
        som: bool,
    },
    /// Lists open page tabs.
    Tabs,
    /// Opens a new tab at `url` and focuses it.
    OpenTab(String),
    /// Switches to 1-based tab index.
    SwitchTab(u32),
    /// Closes 1-based tab index.
    CloseTab(u32),
    /// Hovers over numbered element `n`.
    Hover(u32),
    /// Zero-token SHA-256 Page Watch hash for `url` (+ optional CSS selector).
    PageWatchHash {
        url: String,
        selector: Option<String>,
    },
}

impl Action {
    pub fn parse(args: &Map<String, Value>) -> Result<Action, String> {
        if let Some(p) = args.get("profile").and_then(Value::as_str)
            && !profile_name_ok(p)
        {
            return Err("`profile` must be 1 to 32 letters, digits, `-` or `_`".into());
        }
        let element = || match args.get("element").and_then(Value::as_u64) {
            Some(n @ 1..=10_000) => Ok(n as u32),
            _ => Err("`element` must be the number of an element on the page".to_owned()),
        };
        match args.get("action").and_then(Value::as_str) {
            Some("open") => {
                let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
                if !web(url) {
                    return Err("`url` must be an http or https address".into());
                }
                Ok(Action::Open(url.to_owned()))
            }
            Some("look") => Ok(Action::Look),
            Some("click") => Ok(Action::Click(element()?)),
            Some("type") => {
                let typed = match (args.get("text"), args.get("secret")) {
                    (Some(_), Some(_)) => return Err("give `text` or `secret`, not both".into()),
                    (_, Some(name)) => match name.as_str() {
                        Some(name) if proto::secrets::name_ok(name) => Typed::Secret(name.to_owned()),
                        _ => return Err("`secret` must be the name of a secret you were given".into()),
                    },
                    (text, None) => {
                        let text = text.and_then(Value::as_str).unwrap_or("");
                        if text.chars().count() > MAX_TYPED {
                            return Err(format!("`text` may be {MAX_TYPED} characters"));
                        }
                        Typed::Text(text.to_owned())
                    }
                };
                let submit = args.get("submit").and_then(Value::as_bool).unwrap_or(false);
                Ok(Action::Type {
                    element: element()?,
                    text: typed,
                    submit,
                })
            }
            Some("back") => Ok(Action::Back),
            Some("forward") => Ok(Action::Forward),
            Some("reload") => Ok(Action::Reload),
            Some("scroll") => match args.get("direction").and_then(Value::as_str) {
                Some("up") => Ok(Action::Scroll { down: false }),
                Some("down") => Ok(Action::Scroll { down: true }),
                _ => Err("`direction` must be up or down".into()),
            },
            Some("press") => {
                let name = args.get("key").and_then(Value::as_str).unwrap_or("");
                let Some(&(key, ..)) = KEYS.iter().find(|k| k.0 == name) else {
                    let names: Vec<_> = KEYS.iter().map(|k| k.0).collect();
                    return Err(format!("`key` must be one of {}", names.join(", ")));
                };
                let element = match args.get("element") {
                    None | Some(Value::Null) => None,
                    Some(_) => Some(element()?),
                };
                Ok(Action::Press { key, element })
            }
            Some("select") => {
                let element = element()?;
                let option = args.get("option").and_then(Value::as_str).unwrap_or("").trim();
                if option.is_empty() || option.chars().count() > 200 {
                    return Err("`option` must be the visible text of an option, at most 200 characters".into());
                }
                Ok(Action::Select {
                    element,
                    option: option.to_owned(),
                })
            }
            Some("wait") => match args.get("seconds").and_then(Value::as_u64) {
                Some(seconds @ 1..=10) => Ok(Action::Wait(seconds)),
                _ => Err("`seconds` must be a whole number from 1 to 10".into()),
            },
            Some("wait_for") => {
                let selector = args
                    .get("selector")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if selector.is_none() && text.is_none() {
                    return Err("`wait_for` requires `selector` or `text`".into());
                }
                let seconds = args
                    .get("seconds")
                    .and_then(Value::as_u64)
                    .unwrap_or(5)
                    .clamp(1, 10);
                Ok(Action::WaitFor {
                    selector,
                    text,
                    seconds,
                })
            }
            Some("screenshot") => {
                let som = args.get("som").and_then(Value::as_bool).unwrap_or(false);
                Ok(Action::Screenshot { som })
            }
            Some("tabs") => Ok(Action::Tabs),
            Some("open_tab") => {
                let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
                if !web(url) {
                    return Err("`url` must be an http or https address".into());
                }
                Ok(Action::OpenTab(url.to_owned()))
            }
            Some("switch_tab") => match args.get("tab").and_then(Value::as_u64) {
                Some(n @ 1..=100) => Ok(Action::SwitchTab(n as u32)),
                _ => Err("`tab` must be a 1-based tab number".into()),
            },
            Some("close_tab") => match args.get("tab").and_then(Value::as_u64) {
                Some(n @ 1..=100) => Ok(Action::CloseTab(n as u32)),
                _ => Err("`tab` must be a 1-based tab number".into()),
            },
            Some("hover") => Ok(Action::Hover(element()?)),
            Some("page_watch_hash") => {
                let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
                if !web(url) {
                    return Err("`url` must be an http or https address".into());
                }
                let selector = args
                    .get("selector")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                Ok(Action::PageWatchHash {
                    url: url.to_owned(),
                    selector,
                })
            }
            _ => Err("`action` must be open, look, click, type, scroll, press, select, back, forward, reload, wait, wait_for, screenshot, tabs, open_tab, switch_tab, close_tab, hover or page_watch_hash".into()),
        }
    }
}

/// An address the browser may be sent to: a web page, never a file of this Mac or the
/// browser's own pages.
fn web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let odd = url.chars().any(|c| c.is_whitespace() || c.is_control());
    (lower.starts_with("http://") || lower.starts_with("https://")) && !odd && url.len() <= 8192
}

/// The Chrome to run: `$APPD_CHROME`, else Google Chrome or Chromium in `/Applications`.
fn program() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("APPD_CHROME").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.exists())
}

/// A secret of a bot as the browser needs it. No `Debug`: a value must not get into a log.
pub struct Secret {
    pub name: String,
    /// The host it may be typed on.
    pub site: String,
    /// Optional sub-profile scope (`""` = any profile; `"work"` = only the `work` profile).
    pub profile: String,
    pub value: String,
}

/// `value` as a form or an address writes it: letters, digits and a few marks as they are,
/// the rest as `%XX`, and a space as `+` in a form.
fn percent(value: &str, form: bool) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'*' if form => out.push('*'),
            b'~' if !form => out.push('~'),
            b' ' if form => out.push('+'),
            b'-' | b'.' | b'_' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `text` with each secret's value, as it is and as a form or an address would write it,
/// replaced by a marker: text that goes back to the model must not hold one.
// shortcut: other forms (base64, a value split by markup) are not recognised; upgrade if a
// page is seen to show one back.
pub fn redact(text: &str, secrets: &[Secret]) -> String {
    let pairs: Vec<(&str, &str)> = secrets
        .iter()
        .map(|s| (s.name.as_str(), s.value.as_str()))
        .collect();
    proto::secrets::scrub(text, &pairs)
}

/// One action, and whom to tell what came of it.
pub struct Job {
    pub request: String,
    pub generation: u64,
    pub action: Action,
    /// Set when the engine no longer waits (its turn ended): a job not begun is dropped.
    pub cancelled: Arc<AtomicBool>,
    /// The bot's secrets with their values: for a `type` that names one, and for hiding any
    /// of them that a page shows back.
    pub secrets: Vec<Secret>,
}

enum Work {
    Act(Job),
    HandBack,
    StartRecording {
        url: Option<String>,
        reply: Sender<Result<(), String>>,
    },
}

/// The service's side of a bot's browser: the thread that drives it runs until the service
/// stops.
#[derive(Clone)]
pub struct Handle {
    work: Sender<Work>,
    taken: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    steps: Arc<Mutex<Vec<RecordedStep>>>,
}

impl Handle {
    /// `proxy`: the port of the proxy that holds the browser to the bot's hosts, for a bot
    /// with a network limit.
    pub fn start(bot: &str, profile: PathBuf, tx: Sender<Msg>, proxy: Option<u16>) -> Handle {
        let (work, jobs) = mpsc::channel();
        let taken = Arc::new(AtomicBool::new(false));
        let recording = Arc::new(AtomicBool::new(false));
        let steps = Arc::new(Mutex::new(Vec::new()));
        let profile_name = profile
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|s| s.split_once("--").map(|(_, p)| p.to_owned()))
            .unwrap_or_else(|| "default".to_owned());
        let mut browser = Browser {
            bot: bot.to_owned(),
            profile,
            profile_name,
            tx,
            taken: taken.clone(),
            recording: recording.clone(),
            steps: steps.clone(),
            proxy,
            chrome: None,
            last_used: Instant::now(),
        };
        thread::spawn(move || browser.serve(jobs));
        Handle {
            work,
            taken,
            recording,
            steps,
        }
    }

    pub fn act(&self, job: Job) {
        let _ = self.work.send(Work::Act(job));
    }

    /// Whether the user has the browser.
    pub fn taken(&self) -> bool {
        self.taken.load(Ordering::SeqCst)
    }

    /// Whether a skill recording session is active on this browser.
    pub fn recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    /// Starts recording user actions in the bot's browser, launching and attaching Chrome if
    /// needed (optionally navigating to `url`). Blocks on the browser thread's reply: call off
    /// `Core::run`.
    pub fn start_recording(&self, url: Option<String>) -> Result<(), String> {
        if let Some(ref u) = url
            && !web(u)
        {
            return Err("`url` must be an http or https address".into());
        }
        let (tx, rx) = mpsc::channel();
        self.work
            .send(Work::StartRecording { url, reply: tx })
            .map_err(|_| "the browser stopped".to_owned())?;
        rx.recv().map_err(|_| "the browser stopped".to_owned())?
    }

    /// Stops recording and returns all captured steps since `start_recording`.
    pub fn stop_recording(&self) -> Vec<RecordedStep> {
        self.recording.store(false, Ordering::SeqCst);
        let mut steps = self.steps.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *steps)
    }

    /// The user hands the browser back: a waiting action goes on.
    pub fn hand_back(&self) {
        if self.taken.swap(false, Ordering::SeqCst) {
            let _ = self.work.send(Work::HandBack);
        }
    }
}

/// Formats recorded browser steps as a clean, editable `SKILL.md` draft. Password fields and any
/// values matching the bot's saved Secrets are replaced with `Secret: <name>` placeholders and
/// never appear in raw form.
pub fn draft_skill(
    name: &str,
    description: &str,
    steps: &[RecordedStep],
    secrets: &[Secret],
) -> String {
    let mut out = format!(
        "---\nname: {name}\ndescription: {description}\n---\n\n\
         Use the browser tool to repeat this workflow:\n\n"
    );
    let mut lines = Vec::new();
    let mut last_url = String::new();
    for step in steps {
        let clean_url = redact(&step.url, secrets);
        let clean_label = redact(step.label.trim(), secrets);
        let clean_selector = redact(step.selector.trim(), secrets);
        let target = match (clean_label.is_empty(), clean_selector.is_empty()) {
            (false, false) => format!("\"{clean_label}\" (`{clean_selector}`)"),
            (false, true) => format!("\"{clean_label}\""),
            (true, false) => format!("`{clean_selector}`"),
            (true, true) => "the element".to_owned(),
        };
        match step.kind.as_str() {
            "open" if !clean_url.is_empty() => {
                if clean_url == last_url {
                    continue;
                }
                last_url = clean_url.clone();
                lines.push(format!("Open `{clean_url}`."));
            }
            "click" => {
                let role = if step.role.is_empty() {
                    "element"
                } else {
                    step.role.as_str()
                };
                lines.push(format!("Click {role} {target}."));
            }
            "select" => {
                let opt = redact_step_value(&step.value, secrets);
                lines.push(format!("Select `{opt}` in {target}."));
            }
            "type" => {
                if step.password {
                    let host = proto::secrets::host(&step.url);
                    let secret_ref = host
                        .as_deref()
                        .and_then(|h| secrets.iter().find(|s| s.site == h))
                        .map(|s| format!("Secret: {}", s.name))
                        .unwrap_or_else(|| "Secret: <secret-name>".to_owned());
                    lines.push(format!("Type `{secret_ref}` into password field {target}."));
                } else {
                    let val = redact_step_value(&step.value, secrets);
                    lines.push(format!("Type `{val}` into {target}."));
                }
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        out.push_str("1. Open the target page in the browser and complete the task.\n");
    } else {
        for (i, line) in lines.iter().enumerate() {
            out.push_str(&format!("{}. {line}\n", i + 1));
        }
    }
    out
}

/// Replaces any exact or embedded bot Secret value with `Secret: <name>` so recorded skill drafts
/// never contain raw secret values.
fn redact_step_value(value: &str, secrets: &[Secret]) -> String {
    let mut longest_first: Vec<&Secret> = secrets.iter().filter(|s| !s.value.is_empty()).collect();
    longest_first.sort_by_key(|s| std::cmp::Reverse(s.value.len()));
    let mut out = value.to_owned();
    for s in longest_first {
        let placeholder = format!("Secret: {}", s.name);
        for form in [
            s.value.clone(),
            percent(&s.value, true),
            percent(&s.value, false),
        ] {
            if out == form {
                return placeholder;
            }
            out = out.replace(&form, &placeholder);
        }
    }
    out
}

/// A running Chrome, and the page it is driven on.
struct Chrome {
    child: Child,
    to: File,
    replies: Receiver<Value>,
    /// Set by the reader when Chrome closed its end.
    gone: Arc<AtomicBool>,
    next: u64,
    /// The page's DevTools session, once attached.
    page: Option<String>,
    /// Set while the service itself presses a key: Chrome makes that a person's input.
    acting: Arc<AtomicBool>,
}

struct Browser {
    bot: String,
    profile: PathBuf,
    profile_name: String,
    tx: Sender<Msg>,
    taken: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    steps: Arc<Mutex<Vec<RecordedStep>>>,
    proxy: Option<u16>,
    chrome: Option<Chrome>,
    last_used: Instant,
}

impl Browser {
    fn serve(&mut self, jobs: Receiver<Work>) {
        let mut waiting: Option<Job> = None;
        let idle_limit = idle_hibernate_duration();
        loop {
            match jobs.recv_timeout(Duration::from_millis(500)) {
                Ok(Work::Act(job)) if self.taken.load(Ordering::SeqCst) => {
                    // The user has the browser: this waits. A newer action replaces an older
                    // one, whose turn has ended.
                    waiting = Some(job);
                    continue;
                }
                Ok(Work::Act(job)) => {
                    self.last_used = Instant::now();
                    self.run(job);
                }
                Ok(Work::HandBack) => {
                    self.last_used = Instant::now();
                    if let Some(job) = waiting.take() {
                        self.run(job);
                    }
                }
                Ok(Work::StartRecording { url, reply }) => {
                    self.last_used = Instant::now();
                    let result = self.begin_recording(url.as_deref());
                    let _ = reply.send(result);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.chrome.is_some()
                        && waiting.is_none()
                        && !self.taken.load(Ordering::SeqCst)
                        && !self.recording.load(Ordering::SeqCst)
                        && self.last_used.elapsed() >= idle_limit
                    {
                        self.hibernate();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.hibernate();
    }

    /// Persists open tab URLs and shuts down idle Chrome cleanly (wiping ephemeral profiles).
    fn hibernate(&mut self) {
        if let Some(mut chrome) = self.chrome.take() {
            if self.profile_name != "ephemeral"
                && let Ok(tabs) = chrome.list_tab_urls()
                && !tabs.is_empty()
            {
                let tabs_file = self.profile.with_extension("tabs.json");
                let _ = std::fs::write(&tabs_file, json!({"tabs": tabs}).to_string());
            }
            let _ = chrome.child.kill();
            let _ = chrome.child.wait();
            if self.profile_name == "ephemeral" {
                let _ = std::fs::remove_dir_all(&self.profile);
            }
            crate::sys::log!(
                "bot {}: browser hibernated ({})",
                self.bot,
                self.profile_name
            );
        }
    }

    fn begin_recording(&mut self, url: Option<&str>) -> Result<(), String> {
        {
            let mut steps = self.steps.lock().unwrap_or_else(|e| e.into_inner());
            steps.clear();
        }
        let gone = self
            .chrome
            .as_ref()
            .is_some_and(|c| c.gone.load(Ordering::SeqCst));
        if gone && let Some(mut chrome) = self.chrome.take() {
            let _ = chrome.child.kill();
            let _ = chrome.child.wait();
        }
        if self.chrome.is_none() {
            self.chrome = Some(self.launch()?);
        }
        let chrome = self.chrome.as_mut().expect("launched above");
        let page = match chrome.page() {
            Ok(page) => page,
            Err(_) => {
                chrome.page = None;
                chrome.page()?
            }
        };
        self.recording.store(true, Ordering::SeqCst);
        if let Some(u) = url {
            let went = chrome.call(Some(&page), "Page.navigate", json!({"url": u}))?;
            if let Some(error) = went["errorText"].as_str().filter(|e| !e.is_empty()) {
                self.recording.store(false, Ordering::SeqCst);
                return Err(format!("{u} did not open: {error}"));
            }
        }
        Ok(())
    }

    fn run(&mut self, job: Job) {
        if job.cancelled.load(Ordering::SeqCst) {
            return;
        }
        let result = self
            .act(&job.action, &job.secrets)
            .map(|page| redact(&page, &job.secrets))
            .map_err(|why| redact(&why, &job.secrets));
        let _ = self.tx.send(Msg::Browsed {
            bot: self.bot.clone(),
            generation: job.generation,
            request: job.request,
            result,
        });
    }

    fn act(&mut self, action: &Action, secrets: &[Secret]) -> Result<String, String> {
        let gone = self
            .chrome
            .as_ref()
            .is_some_and(|c| c.gone.load(Ordering::SeqCst));
        if gone && let Some(mut chrome) = self.chrome.take() {
            let _ = chrome.child.kill();
            let _ = chrome.child.wait();
        }
        if self.chrome.is_none() {
            self.chrome = Some(self.launch()?);
        }
        let chrome = self.chrome.as_mut().expect("launched above");
        // The page may have been closed by the user: then another is found or opened, once.
        let page = match chrome.page() {
            Ok(page) => page,
            Err(_) => {
                chrome.page = None;
                chrome.page()?
            }
        };
        chrome.act(&page, action, secrets, &self.profile_name)
    }

    fn launch(&self) -> Result<Chrome, String> {
        let program = program().ok_or(
            "No Chrome or Chromium is installed in /Applications, so there is no browser. Bate does not install one.",
        )?;
        std::fs::create_dir_all(&self.profile)
            .map_err(|e| format!("cannot make the browser's folder: {e}"))?;
        // Until Chrome has its ends and they are closed here, no other program may start:
        // it would keep them, and with them the whole browser.
        let spawning = crate::sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (chrome_in, to_chrome) = pipe().map_err(|e| e.to_string())?;
        let (from_chrome, chrome_out) = pipe().map_err(|e| e.to_string())?;
        let mut command = Command::new(&program);
        command
            .arg(format!("--user-data-dir={}", self.profile.display()))
            .args([
                "--remote-debugging-pipe",
                "--no-first-run",
                "--no-default-browser-check",
                "about:blank",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // A bot with a network limit: every request of the browser goes to the proxy that holds
        // it to the bot's hosts (`<-loopback>`: this Mac's own addresses too, which Chrome
        // would otherwise reach direct), and no peer-to-peer way round it.
        if let Some(port) = self.proxy {
            command.args([
                format!("--proxy-server=http://127.0.0.1:{port}"),
                "--proxy-bypass-list=<-loopback>".to_owned(),
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
            ]);
        }
        let (fd_in, fd_out) = (chrome_in, chrome_out);
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // Chrome reads its commands on 3 and writes on 4. Copied high first, so
                // neither copy overwrites the other.
                let (a, b) = (
                    libc::fcntl(fd_in, libc::F_DUPFD, 10),
                    libc::fcntl(fd_out, libc::F_DUPFD, 10),
                );
                if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                    return Err(io::Error::last_os_error());
                }
                libc::close(a);
                libc::close(b);
                Ok(())
            });
        }
        let spawned = command.spawn();
        // SAFETY: the child's ends, which this process no longer needs.
        unsafe {
            libc::close(fd_in);
            libc::close(fd_out);
        }
        drop(spawning);
        let child = spawned.map_err(|e| format!("cannot start {}: {e}", program.display()))?;
        // SAFETY: fresh descriptors from `pipe`, owned from here on.
        let (to, from) = unsafe { (File::from_raw_fd(to_chrome), File::from_raw_fd(from_chrome)) };
        let (replies_tx, replies) = mpsc::channel();
        let gone = Arc::new(AtomicBool::new(false));
        let acting = Arc::new(AtomicBool::new(false));
        let (taken, recording, steps, tx, bot, ended, quiet) = (
            self.taken.clone(),
            self.recording.clone(),
            self.steps.clone(),
            self.tx.clone(),
            self.bot.clone(),
            gone.clone(),
            acting.clone(),
        );
        thread::spawn(move || {
            let mut reader = BufReader::new(from);
            let mut message = Vec::new();
            loop {
                message.clear();
                let read = (&mut reader)
                    .take(MAX_MESSAGE as u64)
                    .read_until(0, &mut message);
                match read {
                    Ok(n) if n > 0 && message.last() == Some(&0) => {}
                    // Too long (a page may log anything): passed over, not the end.
                    Ok(n) if n == MAX_MESSAGE => {
                        if reader.skip_until(0).is_ok_and(|n| n > 0) {
                            continue;
                        }
                        ended.store(true, Ordering::SeqCst);
                        return;
                    }
                    _ => {
                        ended.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                let Ok(message) = serde_json::from_slice::<Value>(&message[..message.len() - 1])
                else {
                    continue;
                };
                if message["method"] == "Runtime.bindingCalled"
                    && message["params"]["name"] == BINDING
                {
                    let payload = message["params"]["payload"].as_str().unwrap_or("");
                    if payload.starts_with('{') {
                        if recording.load(Ordering::SeqCst)
                            && !quiet.load(Ordering::SeqCst)
                            && let Ok(mut step) = serde_json::from_str::<RecordedStep>(payload)
                        {
                            // Never keep any value from a password field even if a caller sent one.
                            if step.password {
                                step.value.clear();
                            }
                            let mut list = steps.lock().unwrap_or_else(|e| e.into_inner());
                            if list.len() < MAX_RECORDED_STEPS {
                                list.push(step);
                            }
                        }
                    } else if !quiet.load(Ordering::SeqCst) && !taken.swap(true, Ordering::SeqCst) {
                        let _ = tx.send(Msg::BrowserTaken { bot: bot.clone() });
                    }
                } else if message.get("id").is_some() && replies_tx.send(message).is_err() {
                    return;
                }
            }
        });
        let mut chrome = Chrome {
            child,
            to,
            replies,
            gone,
            next: 0,
            page: None,
            acting,
        };
        // No downloads: Chrome is not kept to the bot's folder, and would write wherever the
        // folder's links point.
        let kept = chrome.call(
            None,
            "Browser.setDownloadBehavior",
            json!({"behavior": "deny"}),
        );
        if let Err(e) = kept {
            let _ = chrome.child.kill();
            let _ = chrome.child.wait();
            return Err(format!("the browser did not start: {e}"));
        }
        Ok(chrome)
    }
}

/// A pipe whose ends are closed in any program this one starts.
fn pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        // SAFETY: descriptors just made.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // Read end, write end.
    Ok((fds[0], fds[1]))
}

fn gone(n: u32) -> String {
    format!("There is no element {n} on the page now: look again.")
}

impl Chrome {
    /// One DevTools call; `session`: on that page, else on the browser.
    fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.to
            .write_all(&bytes)
            .map_err(|_| "the browser was closed".to_owned())?;
        let deadline = std::time::Instant::now() + CALL;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.replies.recv_timeout(left) {
                Ok(reply) if reply["id"] == id => {
                    return match reply.get("error") {
                        Some(error) => {
                            Err(error["message"].as_str().unwrap_or("failed").to_owned())
                        }
                        None => Ok(reply["result"].clone()),
                    };
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("the browser did not answer {method}"));
                }
                Err(RecvTimeoutError::Disconnected) => return Err("the browser was closed".into()),
            }
        }
    }

    /// The page the bot works on: the one attached to, else the first tab, else a new one.
    fn page(&mut self) -> Result<String, String> {
        if let Some(page) = &self.page {
            // Still there?
            let page = page.clone();
            self.call(Some(&page), "Runtime.evaluate", json!({"expression": "1"}))?;
            return Ok(page);
        }
        let targets = self.call(None, "Target.getTargets", json!({}))?;
        let found = targets["targetInfos"].as_array().and_then(|all| {
            all.iter()
                .find(|t| t["type"] == "page")
                .and_then(|t| t["targetId"].as_str().map(str::to_owned))
        });
        let target = match found {
            Some(target) => target,
            None => {
                let made = self.call(None, "Target.createTarget", json!({"url": "about:blank"}))?;
                made["targetId"]
                    .as_str()
                    .ok_or("no page was opened")?
                    .to_owned()
            }
        };
        let attached = self.call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
        )?;
        let page = attached["sessionId"]
            .as_str()
            .ok_or("the page could not be used")?
            .to_owned();
        let session = Some(page.as_str());
        self.call(session, "Page.enable", json!({}))?;
        // Without it, the page's calls of the binding are not reported.
        self.call(session, "Runtime.enable", json!({}))?;
        self.call(
            session,
            "Runtime.addBinding",
            json!({"name": BINDING, "executionContextName": WORLD}),
        )?;
        self.call(
            session,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": WATCH, "worldName": WORLD}),
        )?;
        // The page already open gets it too.
        let tree = self.call(session, "Page.getFrameTree", json!({}))?;
        let frame = tree["frameTree"]["frame"]["id"].clone();
        let world = self.call(
            session,
            "Page.createIsolatedWorld",
            json!({"frameId": frame, "worldName": WORLD}),
        )?;
        let context = world["executionContextId"].clone();
        self.call(
            session,
            "Runtime.evaluate",
            json!({"expression": WATCH, "contextId": context}),
        )?;
        self.page = Some(page.clone());
        Ok(page)
    }

    /// Runs `script` in the page; gives what it returns.
    fn eval(&mut self, page: &str, script: &str) -> Result<Value, String> {
        let result = self.call(
            Some(page),
            "Runtime.evaluate",
            json!({"expression": script, "returnByValue": true, "awaitPromise": true}),
        )?;
        if let Some(e) = result.get("exceptionDetails") {
            let why = e["exception"]["description"]
                .as_str()
                .or(e["text"].as_str());
            let why: String = why.unwrap_or("an error").chars().take(300).collect();
            return Err(format!("the page refused: {why}"));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Waits for the page's next frame, at most a second (a page that is not drawn has none):
    /// the page's scroll events are sent in it, so they have run before the page is read.
    fn frame(&mut self, page: &str) -> Result<(), String> {
        let script = "new Promise(r => { requestAnimationFrame(() => r()); setTimeout(r, 1000); })";
        self.eval(page, script).map(drop)
    }

    /// Waits until the page has loaded, for at most `LOAD_MS`.
    fn settle(&mut self, page: &str) {
        let end = now_ms() + LOAD_MS;
        while now_ms() < end {
            if self
                .eval(page, "document.readyState")
                .is_ok_and(|s| s == "complete")
            {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn list_tab_urls(&mut self) -> Result<Vec<(String, String, String)>, String> {
        let targets = self.call(None, "Target.getTargets", json!({}))?;
        let mut tabs = Vec::new();
        for t in targets["targetInfos"].as_array().into_iter().flatten() {
            if t["type"] == "page" {
                let id = t["targetId"].as_str().unwrap_or("").to_owned();
                let url = t["url"].as_str().unwrap_or("").to_owned();
                let title = t["title"].as_str().unwrap_or("").to_owned();
                tabs.push((id, title, url));
            }
        }
        Ok(tabs)
    }

    fn act(
        &mut self,
        page: &str,
        action: &Action,
        secrets: &[Secret],
        active_profile: &str,
    ) -> Result<String, String> {
        match action {
            Action::Open(url) => {
                let went = self.call(Some(page), "Page.navigate", json!({"url": url}))?;
                if let Some(error) = went["errorText"].as_str().filter(|e| !e.is_empty()) {
                    return Err(format!("{url} did not open: {error}"));
                }
            }
            Action::Look => {}
            Action::Click(n) => {
                let done = self.eval(page, &format!("(() => {{ const e = (window.__bate || [])[{n} - 1]; if (!e || !e.isConnected) return false; e.scrollIntoView({{block: 'center'}}); e.focus(); e.click(); return true; }})()"))?;
                if done != true {
                    return Err(gone(*n));
                }
                thread::sleep(Duration::from_millis(300));
            }
            Action::Type {
                element,
                text,
                submit,
            } => {
                // The host and the kind of field are checked in the page, in the same script that
                // types, so that no navigation can come between them. `===` and `||` only: nothing
                // the page can replace (a method of `String`, of `Array`) decides. A secret goes only
                // into a password field, whose value is never shown back or put back by the browser;
                // the field is marked, so that `look` never reports its value, whatever the page
                // makes of its type later (a "show password" button).
                let (value, guard, mark, site) = match text {
                    Typed::Text(text) => (text.as_str(), "true".to_owned(), String::new(), ""),
                    Typed::Secret(name) => {
                        let secret = secrets.iter().find(|s| s.name == *name).ok_or_else(|| {
                            format!("You have no secret named {name}. Ask the person for it with request_secret.")
                        })?;
                        if !secret.profile.is_empty() && secret.profile != active_profile {
                            return Err(format!(
                                "Nothing was typed: secret `{name}` is scoped to browser profile `{}` (active profile is `{active_profile}`).",
                                secret.profile
                            ));
                        }
                        let host = serde_json::to_string(&secret.site).expect("a string");
                        let guard = format!(
                            "location.hostname === {host} && (location.protocol === 'https:' || location.hostname === 'localhost' || location.hostname === '127.0.0.1')"
                        );
                        let mark = "if (!(e.tagName === 'INPUT' && e.type === 'password')) return 'not password'; (window.__bateSecret = window.__bateSecret || new WeakSet()).add(e);".to_owned();
                        (secret.value.as_str(), guard, mark, secret.site.as_str())
                    }
                };
                let text = serde_json::to_string(value).expect("a string");
                let done = self.eval(page, &format!("(() => {{ if (!({guard})) return 'other site'; const e = (window.__bate || [])[{element} - 1]; if (!e || !e.isConnected) return false; {mark} e.focus(); if (e.isContentEditable) {{ e.textContent = {text}; }} else {{ const kind = e instanceof HTMLTextAreaElement ? HTMLTextAreaElement : e instanceof HTMLSelectElement ? HTMLSelectElement : HTMLInputElement; const set = Object.getOwnPropertyDescriptor(kind.prototype, 'value').set; set.call(e, {text}); }} e.dispatchEvent(new Event('input', {{bubbles: true}})); e.dispatchEvent(new Event('change', {{bubbles: true}})); if ({submit}) {{ if (e.form) e.form.requestSubmit(); else e.dispatchEvent(new KeyboardEvent('keydown', {{key: 'Enter', bubbles: true}})); }} return true; }})()"))?;
                if done == "other site" {
                    return Err(format!(
                        "Nothing was typed: this page is not on {site} with https, the one place that secret may be typed."
                    ));
                }
                if done == "not password" {
                    return Err("Nothing was typed: a secret goes only into a password field (an element shown as `password field`), never into a text field, a text area or an editable page.".into());
                }
                if done != true {
                    return Err(gone(*element));
                }
                thread::sleep(Duration::from_millis(300));
            }
            Action::Back => {
                self.eval(page, "history.back()")?;
                thread::sleep(Duration::from_millis(300));
            }
            Action::Forward => {
                self.eval(page, "history.forward()")?;
                thread::sleep(Duration::from_millis(300));
            }
            Action::Reload => {
                self.call(Some(page), "Page.reload", json!({}))?;
                thread::sleep(Duration::from_millis(300));
            }
            Action::Scroll { down } => {
                let sign = if *down { "" } else { "-" };
                self.eval(
                    page,
                    &format!("window.scrollBy(0, {sign}window.innerHeight * 0.9)"),
                )?;
                self.frame(page)?;
            }
            Action::Press { key, element } => {
                if let Some(n) = element {
                    let done = self.eval(page, &format!("(() => {{ const e = (window.__bate || [])[{n} - 1]; if (!e || !e.isConnected) return false; e.scrollIntoView({{block: 'center'}}); e.focus(); return true; }})()"))?;
                    if done != true {
                        return Err(gone(*n));
                    }
                }
                // Deleting a letter of a secret leaves all but one of its letters in the field, which
                // a form sent with Enter would put in the address.
                if *key == "Backspace"
                    && self.eval(page, "(window.__bateSecret && window.__bateSecret.has(document.activeElement)) === true")? == true
                {
                    return Err("Nothing was pressed: the field holds a secret, and Backspace would change it. Type the secret again to replace it.".into());
                }
                let &(_, code, text) = KEYS.iter().find(|k| k.0 == *key).expect("parsed");
                // The page cannot tell this key from a person's: the watch must not take it
                // for the user, so it is silent until the key has been handled.
                self.acting.store(true, Ordering::SeqCst);
                let sent = [if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "keyUp"]
                    .into_iter()
                    .try_for_each(|kind| {
                        let text = if kind == "keyUp" { "" } else { text };
                        let key = json!({"type": kind, "key": key, "code": key, "windowsVirtualKeyCode": code, "text": text});
                        self.call(Some(page), "Input.dispatchKeyEvent", key).map(drop)
                    });
                thread::sleep(Duration::from_millis(300));
                self.acting.store(false, Ordering::SeqCst);
                sent?;
                self.frame(page)?;
            }
            Action::Select { element, option } => {
                let option = serde_json::to_string(option).expect("a string");
                let done = self.eval(page, &format!("(() => {{ const e = (window.__bate || [])[{element} - 1]; if (!e || !e.isConnected) return null; if (!(e instanceof HTMLSelectElement) || e.multiple) return 'Element {element} is not a dropdown.'; const norm = s => s.trim().replace(/\\s+/g, ' '); const o = [...e.options].find(o => norm(o.text) === norm({option})); if (!o) return 'Element {element} has no option with that text. Its options: ' + [...e.options].map(o => norm(o.text)).join(' | ').slice(0, 500); if (o.disabled) return 'That option is disabled.'; e.focus(); o.selected = true; e.dispatchEvent(new Event('input', {{bubbles: true}})); e.dispatchEvent(new Event('change', {{bubbles: true}})); return 'ok'; }})()"))?;
                match done.as_str() {
                    Some("ok") => {}
                    Some(why) => return Err(why.to_owned()),
                    None => return Err(gone(*element)),
                }
                thread::sleep(Duration::from_millis(300));
            }
            Action::Wait(seconds) => thread::sleep(Duration::from_secs(*seconds)),
            Action::WaitFor {
                selector,
                text,
                seconds,
            } => {
                let deadline = Instant::now() + Duration::from_secs(*seconds);
                let sel_js = serde_json::to_string(selector.as_deref().unwrap_or("")).unwrap();
                let txt_js = serde_json::to_string(text.as_deref().unwrap_or("")).unwrap();
                let mut found = false;
                while Instant::now() < deadline {
                    let ok = self.eval(
                        page,
                        &format!(
                            "(() => {{ const s = {sel_js}; const t = {txt_js}; if (s && !document.querySelector(s)) return false; if (t && !(document.body && document.body.innerText.includes(t))) return false; return true; }})()"
                        ),
                    )?;
                    if ok == true {
                        found = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(150));
                }
                if !found {
                    return Err(format!("timed out after {seconds}s waiting for condition"));
                }
            }
            Action::Hover(n) => {
                let pos = self.eval(
                    page,
                    &format!(
                        "(() => {{ const e = (window.__bate || [])[{n} - 1]; if (!e || !e.isConnected) return null; e.scrollIntoView({{block: 'center'}}); const r = e.getBoundingClientRect(); return {{x: r.left + r.width / 2, y: r.top + r.height / 2}}; }})()"
                    ),
                )?;
                let (Some(x), Some(y)) = (pos["x"].as_f64(), pos["y"].as_f64()) else {
                    return Err(gone(*n));
                };
                self.acting.store(true, Ordering::SeqCst);
                let _ = self.call(
                    Some(page),
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseMoved", "x": x, "y": y}),
                );
                self.acting.store(false, Ordering::SeqCst);
                self.frame(page)?;
            }
            Action::Tabs => {
                let tabs = self.list_tab_urls()?;
                let mut out = String::from("Tabs:\n");
                for (i, (_, title, url)) in tabs.iter().enumerate() {
                    out.push_str(&format!("[{}] {} — {}\n", i + 1, title, url));
                }
                return Ok(out.trim_end().to_owned());
            }
            Action::OpenTab(url) => {
                let made = self.call(None, "Target.createTarget", json!({"url": url}))?;
                let target = made["targetId"]
                    .as_str()
                    .ok_or("could not open tab")?
                    .to_owned();
                let attached = self.call(
                    None,
                    "Target.attachToTarget",
                    json!({"targetId": target, "flatten": true}),
                )?;
                let new_page = attached["sessionId"]
                    .as_str()
                    .ok_or("could not attach new tab")?
                    .to_owned();
                self.call(Some(&new_page), "Page.enable", json!({}))?;
                self.call(Some(&new_page), "Runtime.enable", json!({}))?;
                self.page = Some(new_page.clone());
                self.settle(&new_page);
                return self.look(&new_page);
            }
            Action::SwitchTab(idx) => {
                let tabs = self.list_tab_urls()?;
                let Some((target, _, _)) = tabs.get((*idx as usize).saturating_sub(1)) else {
                    return Err(format!("there is no tab {idx} ({} tabs open)", tabs.len()));
                };
                let _ = self.call(None, "Target.activateTarget", json!({"targetId": target}));
                let attached = self.call(
                    None,
                    "Target.attachToTarget",
                    json!({"targetId": target, "flatten": true}),
                )?;
                let new_page = attached["sessionId"]
                    .as_str()
                    .ok_or("could not switch tab")?
                    .to_owned();
                self.call(Some(&new_page), "Page.enable", json!({}))?;
                self.call(Some(&new_page), "Runtime.enable", json!({}))?;
                self.page = Some(new_page.clone());
                return self.look(&new_page);
            }
            Action::CloseTab(idx) => {
                let tabs = self.list_tab_urls()?;
                let Some((target, _, _)) = tabs.get((*idx as usize).saturating_sub(1)) else {
                    return Err(format!("there is no tab {idx} ({} tabs open)", tabs.len()));
                };
                self.call(None, "Target.closeTarget", json!({"targetId": target}))?;
                self.page = None;
                return Ok(format!("Closed tab {idx}."));
            }
            Action::Screenshot { som } => {
                // Ensure `window.__bate` is populated and optionally paint Set-of-Mark overlays.
                let _ = self.look(page);
                if *som {
                    let _ = self.eval(
                        page,
                        r#"(() => {
                          const root = document.createElement('div');
                          root.id = '__bate_som_overlay';
                          root.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';
                          (window.__bate || []).forEach((el, i) => {
                            const r = el.getBoundingClientRect();
                            if (r.width <= 0 || r.height <= 0) return;
                            const box = document.createElement('div');
                            box.style.cssText = `position:fixed;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px;border:2px solid #ef4444;box-sizing:border-box;`;
                            const tag = document.createElement('span');
                            tag.textContent = String(i + 1);
                            tag.style.cssText = 'position:absolute;top:-14px;left:-2px;background:#ef4444;color:#fff;font:bold 11px monospace;padding:0 3px;line-height:13px;';
                            box.appendChild(tag);
                            root.appendChild(box);
                          });
                          document.documentElement.appendChild(root);
                        })()"#,
                    );
                }
                let shot = self.call(
                    Some(page),
                    "Page.captureScreenshot",
                    json!({"format": "jpeg", "quality": 70}),
                );
                if *som {
                    let _ = self.eval(
                        page,
                        "(() => { const r = document.getElementById('__bate_som_overlay'); if (r) r.remove(); })()",
                    );
                }
                let data = shot?["data"]
                    .as_str()
                    .ok_or("Chrome returned no screenshot data")?
                    .to_owned();
                return Ok(json!({
                    "mimeType": "image/jpeg",
                    "som": *som,
                    "bytesBase64": data.len(),
                    "data": data,
                })
                .to_string());
            }
            Action::PageWatchHash { url, selector } => {
                let went = self.call(Some(page), "Page.navigate", json!({"url": url}))?;
                if let Some(error) = went["errorText"].as_str().filter(|e| !e.is_empty()) {
                    return Err(format!("{url} did not open: {error}"));
                }
                self.settle(page);
                let sel = serde_json::to_string(selector.as_deref().unwrap_or("")).unwrap();
                let extracted = self.eval(
                    page,
                    &format!(
                        "(() => {{ const s = {sel}; const node = s ? document.querySelector(s) : document.body; return node ? String(node.innerText || '').trim() : ''; }})()"
                    ),
                )?;
                let text = extracted.as_str().unwrap_or("");
                let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
                let mut hex = String::with_capacity(64);
                for b in digest.as_ref() {
                    hex.push_str(&format!("{b:02x}"));
                }
                let snippet: String = text.chars().take(400).collect();
                return Ok(json!({
                    "sha256": hex,
                    "url": url,
                    "selector": selector,
                    "snippet": snippet,
                })
                .to_string());
            }
        }
        self.settle(page);
        self.look(page)
    }

    /// The page as the bot sees it; the elements it may act on are numbered.
    fn look(&mut self, page: &str) -> Result<String, String> {
        let seen = self.eval(page, &format!("(() => {{
            if (!['http:', 'https:', 'about:'].includes(location.protocol)) return null;
            const all = [...document.querySelectorAll('a[href], button, input, textarea, select, summary, [role=button], [role=link], [contenteditable=true]')];
            const shown = all.filter(e => {{ const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && !e.disabled && e.type !== 'hidden'; }}).slice(0, {MAX_ELEMENTS});
            window.__bate = shown;
            const secret = e => e.type === 'password' || e.autocomplete === 'one-time-code' || (window.__bateSecret && window.__bateSecret.has(e)) === true;
            const name = e => (e.getAttribute('aria-label') || e.innerText || (secret(e) ? '' : e.value) || e.placeholder || e.title || e.name || e.getAttribute('href') || '').trim().replace(/\\s+/g, ' ').slice(0, 80);
            const kind = e => e.tagName === 'A' ? 'link' : e.tagName === 'SELECT' ? 'select' + (e.multiple || !e.selectedOptions.length ? '' : ' (' + e.selectedOptions[0].text.trim().replace(/\\s+/g, ' ') + ')') : e.tagName === 'TEXTAREA' || e.isContentEditable ? 'field' : e.tagName === 'INPUT' ? (['submit', 'button', 'reset', 'image'].includes(e.type) ? 'button' : ['checkbox', 'radio'].includes(e.type) ? e.type + (e.checked ? ' (checked)' : '') : secret(e) ? 'password field' : 'field') : 'button';
            const text = (document.body ? document.body.innerText : '').replace(/\\n{{3,}}/g, '\\n\\n');
            return {{title: document.title.slice(0, 300), url: location.href.slice(0, 2000), text: text.slice(0, {MAX_TEXT}), cut: text.length > {MAX_TEXT},
                elements: shown.map((e, i) => `[${{i + 1}}] ${{kind(e)}} \"${{name(e)}}\"`).join('\\n')}};
        }})()"))?;
        if seen.is_null() {
            return Err(
                "The page is not a web page (the user opened another kind): open a web address."
                    .into(),
            );
        }
        let text = seen["text"].as_str().unwrap_or("");
        let cut = if seen["cut"] == true {
            "\n[the rest of the text is left out]"
        } else {
            ""
        };
        let elements = match seen["elements"].as_str().unwrap_or("") {
            "" => "none",
            list => list,
        };
        Ok(format!(
            "Title: {}\nAddress: {}\n\n{text}{cut}\n\nElements:\n{elements}",
            seen["title"].as_str().unwrap_or(""),
            seen["url"].as_str().unwrap_or(""),
        ))
    }
}

/// Where a bot's browser keeps its profile: in the service's folder, not the bot's, so that
/// the bot's own programs cannot read its cookies.
pub fn profile(home: &Path, bot: &str) -> PathBuf {
    home.join("browsers").join(bot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn only_web_addresses_and_the_listed_actions_pass() {
        let open = |url: &str| Action::parse(&args(json!({"action": "open", "url": url})));
        assert_eq!(
            open("https://example.com/a?b=c"),
            Ok(Action::Open("https://example.com/a?b=c".into()))
        );
        assert_eq!(
            open("HTTP://example.com"),
            Ok(Action::Open("HTTP://example.com".into()))
        );
        for bad in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "chrome://settings",
            "about:blank",
            "data:text/html,x",
            "http://a b",
            "https://x\ny",
        ] {
            assert!(open(bad).is_err(), "{bad}");
        }
        assert!(Action::parse(&args(json!({"action": "click", "element": 0}))).is_err());
        assert!(Action::parse(&args(json!({"action": "click", "element": "1"}))).is_err());
        assert_eq!(
            Action::parse(&args(json!({"action": "click", "element": 3}))),
            Ok(Action::Click(3))
        );
        assert!(Action::parse(&args(json!({"action": "run"}))).is_err());
        let long = "x".repeat(MAX_TYPED + 1);
        assert!(
            Action::parse(&args(json!({"action": "type", "element": 1, "text": long}))).is_err()
        );
    }

    #[test]
    fn the_new_actions_are_checked_when_parsed() {
        let parse = |value: Value| Action::parse(&args(value));
        for (value, want) in [
            (json!({"action": "forward"}), Action::Forward),
            (json!({"action": "reload"}), Action::Reload),
            (
                json!({"action": "scroll", "direction": "up"}),
                Action::Scroll { down: false },
            ),
            (
                json!({"action": "scroll", "direction": "down"}),
                Action::Scroll { down: true },
            ),
            (
                json!({"action": "press", "key": "Tab"}),
                Action::Press {
                    key: "Tab",
                    element: None,
                },
            ),
            (
                json!({"action": "press", "key": "PageDown", "element": 4}),
                Action::Press {
                    key: "PageDown",
                    element: Some(4),
                },
            ),
            (
                json!({"action": "press", "key": "Enter", "element": null}),
                Action::Press {
                    key: "Enter",
                    element: None,
                },
            ),
            (
                json!({"action": "select", "element": 2, "option": "  Green  tea "}),
                Action::Select {
                    element: 2,
                    option: "Green  tea".into(),
                },
            ),
            (json!({"action": "wait", "seconds": 1}), Action::Wait(1)),
            (json!({"action": "wait", "seconds": 10}), Action::Wait(10)),
        ] {
            assert_eq!(parse(value.clone()), Ok(want), "{value}");
        }
        for key in [
            "Enter",
            "Tab",
            "Escape",
            "Backspace",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
            "PageUp",
            "PageDown",
        ] {
            assert!(
                parse(json!({"action": "press", "key": key})).is_ok(),
                "{key}"
            );
        }
        let long = "x".repeat(201);
        for bad in [
            json!({"action": "scroll"}),
            json!({"action": "scroll", "direction": "left"}),
            json!({"action": "scroll", "direction": 1}),
            json!({"action": "press"}),
            json!({"action": "press", "key": "enter"}),
            json!({"action": "press", "key": "F5"}),
            json!({"action": "press", "key": "Control+c"}),
            json!({"action": "press", "key": "Tab", "element": 0}),
            json!({"action": "press", "key": "Tab", "element": "1"}),
            json!({"action": "select", "option": "Red"}),
            json!({"action": "select", "element": 0, "option": "Red"}),
            json!({"action": "select", "element": 1}),
            json!({"action": "select", "element": 1, "option": "  "}),
            json!({"action": "select", "element": 1, "option": 5}),
            json!({"action": "select", "element": 1, "option": long}),
            json!({"action": "wait"}),
            json!({"action": "wait", "seconds": 0}),
            json!({"action": "wait", "seconds": 11}),
            json!({"action": "wait", "seconds": -1}),
            json!({"action": "wait", "seconds": "3"}),
            json!({"action": "wait", "seconds": 1.5}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_secret_is_named_not_given_and_hidden_where_a_page_shows_it_back() {
        let parse = |value: Value| Action::parse(&args(value));
        assert_eq!(
            parse(json!({"action": "type", "element": 2, "secret": "shop", "submit": true})),
            Ok(Action::Type {
                element: 2,
                text: Typed::Secret("shop".into()),
                submit: true
            })
        );
        for bad in [
            json!({"action": "type", "element": 2, "text": "x", "secret": "shop"}),
            json!({"action": "type", "element": 2, "secret": 5}),
            json!({"action": "type", "element": 2, "secret": "a b"}),
            json!({"action": "type", "element": 2, "secret": ""}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }

        let secret = |name: &str, value: &str| Secret {
            name: name.into(),
            site: "example.com".into(),
            profile: String::new(),
            value: value.into(),
        };
        let secrets = [secret("pin", "1234"), secret("shop", "p a&ss!1")];
        // As typed, as a form sends it, as an address writes it; a longer value goes first.
        let shown =
            "https://example.com/?q=p+a%26ss%211 p%20a%26ss%211 p a&ss!1 and 1234 and 12345";
        assert_eq!(
            redact(shown, &secrets),
            "https://example.com/?q=[secret shop] [secret shop] [secret shop] and [secret pin] and [secret pin]5"
        );
        // A value that is empty hides nothing (and cannot loop).
        assert_eq!(redact("text", &[secret("none", "")]), "text");
    }

    #[test]
    fn recorded_steps_draft_a_skill_with_passwords_and_secrets_redacted() {
        let secrets = [
            Secret {
                name: "shop_login".into(),
                site: "shop.example.com".into(),
                profile: String::new(),
                value: "s3cr3t-pass!".into(),
            },
            Secret {
                name: "api_key".into(),
                site: "api.example.com".into(),
                profile: String::new(),
                value: "tok-998877".into(),
            },
        ];
        let steps = vec![
            RecordedStep {
                kind: "open".into(),
                url: "https://shop.example.com/login".into(),
                ..Default::default()
            },
            // Consecutive duplicate open is collapsed.
            RecordedStep {
                kind: "open".into(),
                url: "https://shop.example.com/login".into(),
                ..Default::default()
            },
            RecordedStep {
                kind: "type".into(),
                url: "https://shop.example.com/login".into(),
                label: "Token".into(),
                selector: "#token".into(),
                value: "tok-998877".into(),
                password: false,
                ..Default::default()
            },
            RecordedStep {
                kind: "type".into(),
                url: "https://shop.example.com/login".into(),
                label: "Password".into(),
                selector: "#pw".into(),
                value: "should-never-appear".into(),
                password: true,
                ..Default::default()
            },
            RecordedStep {
                kind: "click".into(),
                url: "https://shop.example.com/login".into(),
                role: "button".into(),
                label: "Sign in".into(),
                selector: "button[name=\"go\"]".into(),
                ..Default::default()
            },
        ];
        let md = draft_skill("shop-signin", "Sign in to shop.", &steps, &secrets);
        assert!(md.contains("name: shop-signin"), "{md}");
        assert!(
            md.contains("1. Open `https://shop.example.com/login`."),
            "{md}"
        );
        assert!(
            md.contains("2. Type `Secret: api_key` into \"Token\" (`#token`)."),
            "{md}"
        );
        assert!(
            md.contains("3. Type `Secret: shop_login` into password field \"Password\" (`#pw`)."),
            "{md}"
        );
        assert!(
            md.contains("4. Click button \"Sign in\" (`button[name=\"go\"]`)."),
            "{md}"
        );
        assert!(!md.contains("s3cr3t-pass!"), "{md}");
        assert!(!md.contains("tok-998877"), "{md}");
        assert!(!md.contains("should-never-appear"), "{md}");
    }

    #[test]
    fn sub_profiles_multi_tab_som_and_page_watch_hash_parse_cleanly() {
        let parse = |value: Value| Action::parse(&args(value));
        assert_eq!(parse(json!({"action": "tabs"})), Ok(Action::Tabs));
        assert_eq!(
            parse(json!({"action": "open_tab", "url": "https://example.com", "profile": "work"})),
            Ok(Action::OpenTab("https://example.com".into()))
        );
        assert_eq!(
            parse(json!({"action": "switch_tab", "tab": 2})),
            Ok(Action::SwitchTab(2))
        );
        assert_eq!(
            parse(json!({"action": "close_tab", "tab": 1})),
            Ok(Action::CloseTab(1))
        );
        assert_eq!(
            parse(json!({"action": "hover", "element": 3})),
            Ok(Action::Hover(3))
        );
        assert_eq!(
            parse(json!({"action": "screenshot", "som": true})),
            Ok(Action::Screenshot { som: true })
        );
        assert_eq!(
            parse(json!({"action": "wait_for", "selector": "#done", "seconds": 4})),
            Ok(Action::WaitFor {
                selector: Some("#done".into()),
                text: None,
                seconds: 4
            })
        );
        assert_eq!(
            parse(
                json!({"action": "page_watch_hash", "url": "https://example.com", "selector": ".price"})
            ),
            Ok(Action::PageWatchHash {
                url: "https://example.com".into(),
                selector: Some(".price".into())
            })
        );
        // Invalid sub-profile names rejected.
        assert!(parse(json!({"action": "tabs", "profile": "../escape"})).is_err());
        assert_eq!(
            profile_dir(Path::new("/b"), "bot1", "default"),
            PathBuf::from("/b/bot1")
        );
        assert_eq!(
            profile_dir(Path::new("/b"), "bot1", "work"),
            PathBuf::from("/b/bot1--work")
        );
    }
}
