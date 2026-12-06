//! A web browser per bot: an installed Chrome (or Chromium) with a profile of the bot's own,
//! in its own window, which the service drives over the DevTools protocol. The bot asks for
//! actions through its engine (`browser` events); only those few actions exist, so nothing
//! the bot runs reaches the browser any other way. The user may click or type in the window:
//! that takes the browser over, and the bot's next action waits until the user hands it back.

use crate::core::Msg;
use crate::sys::now_ms;
use serde_json::{Map, Value, json};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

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
}

impl Action {
    pub fn parse(args: &Map<String, Value>) -> Result<Action, String> {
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
            _ => Err("`action` must be open, look, click, type, scroll, press, select, back, forward, reload or wait".into()),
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
    let mut longest_first: Vec<&Secret> = secrets.iter().filter(|s| !s.value.is_empty()).collect();
    longest_first.sort_by_key(|s| std::cmp::Reverse(s.value.len()));
    let mut text = text.to_owned();
    for s in longest_first {
        let marker = proto::secrets::marker(&s.name);
        for form in [
            s.value.clone(),
            percent(&s.value, true),
            percent(&s.value, false),
        ] {
            text = text.replace(&form, &marker);
        }
    }
    text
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
        let mut browser = Browser {
            bot: bot.to_owned(),
            profile,
            tx,
            taken: taken.clone(),
            recording: recording.clone(),
            steps: steps.clone(),
            proxy,
            chrome: None,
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

/// Tracks the attached page's `WORLD` isolated execution context across CDP events so
/// `window.__bate` and `window.__bateSecret` stay in one persistent isolated world per
/// document, unreachable by untrusted page scripts.
#[derive(Default)]
struct WorldState {
    session: Option<String>,
    main_frame: Option<String>,
    context_id: Option<i64>,
}

impl WorldState {
    fn reset(&mut self, session: Option<String>) {
        self.session = session;
        self.main_frame = None;
        self.context_id = None;
    }

    fn matches_session(&self, message: &Value) -> bool {
        let Some(expected) = self.session.as_deref() else {
            return false;
        };
        message
            .get("sessionId")
            .and_then(Value::as_str)
            .is_none_or(|s| s == expected)
    }

    fn on_event(&mut self, message: &Value) {
        if !self.matches_session(message) {
            return;
        }
        match message["method"].as_str() {
            Some("Runtime.executionContextsCleared") => {
                self.context_id = None;
            }
            Some("Runtime.executionContextDestroyed") => {
                if let Some(id) = message["params"]["executionContextId"].as_i64()
                    && self.context_id == Some(id)
                {
                    self.context_id = None;
                }
            }
            Some("Runtime.executionContextCreated") => {
                let ctx = &message["params"]["context"];
                let is_world = ctx["name"].as_str() == Some(WORLD);
                let is_isolated = ctx["auxData"]["isDefault"].as_bool() == Some(false);
                let same_frame = self
                    .main_frame
                    .as_deref()
                    .is_some_and(|frame| ctx["auxData"]["frameId"].as_str() == Some(frame));
                if is_world
                    && is_isolated
                    && same_frame
                    && let Some(id) = ctx["id"].as_i64()
                {
                    self.context_id = Some(id);
                }
            }
            Some("Page.frameNavigated") => {
                let frame = &message["params"]["frame"];
                if frame.get("parentId").is_none_or(Value::is_null)
                    && let Some(id) = frame["id"].as_str()
                    && self.main_frame.as_deref() != Some(id)
                {
                    self.main_frame = Some(id.to_owned());
                    self.context_id = None;
                }
            }
            _ => {}
        }
    }
}

/// Command-line arguments for launching Chrome with `profile` and optional egress `proxy` port.
fn chrome_args(profile: &Path, proxy: Option<u16>) -> Vec<OsString> {
    let mut user_data_dir = OsString::from("--user-data-dir=");
    user_data_dir.push(profile.as_os_str());
    let mut args = vec![
        user_data_dir,
        OsString::from("--remote-debugging-pipe"),
        OsString::from("--no-first-run"),
        OsString::from("--no-default-browser-check"),
    ];
    // A bot with a network limit: every request of the browser goes to the proxy that holds
    // it to the bot's hosts (`<-loopback>`: this Mac's own addresses too, which Chrome
    // would otherwise reach direct), system DNS is disabled so AsyncDNS/prefetch cannot leak
    // hostnames outside the proxy, and no peer-to-peer way round it.
    if let Some(port) = proxy {
        args.extend([
            OsString::from(format!("--proxy-server=http://127.0.0.1:{port}")),
            OsString::from("--proxy-bypass-list=<-loopback>"),
            OsString::from("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"),
            OsString::from("--force-webrtc-ip-handling-policy=disable_non_proxied_udp"),
        ]);
    }
    args.push(OsString::from("about:blank"));
    args
}

/// Ends `child` and every descendant in its process group (when spawned with `.process_group(0)`).
fn kill_process_group(child: &mut Child) {
    // Only while it is not reaped: then its process group is still its own.
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: a signal to the group of a child that is still ours.
        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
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
    /// Cached `WORLD` isolated execution context for `page`, updated by the reader thread.
    world: Arc<Mutex<WorldState>>,
    /// Set while the service itself presses a key: Chrome makes that a person's input.
    acting: Arc<AtomicBool>,
}

impl Drop for Chrome {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Browser {
    bot: String,
    profile: PathBuf,
    tx: Sender<Msg>,
    taken: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    steps: Arc<Mutex<Vec<RecordedStep>>>,
    proxy: Option<u16>,
    chrome: Option<Chrome>,
}

impl Browser {
    fn serve(&mut self, jobs: Receiver<Work>) {
        let mut waiting: Option<Job> = None;
        for work in jobs {
            match work {
                Work::Act(job) if self.taken.load(Ordering::SeqCst) => {
                    // The user has the browser: this waits. A newer action replaces an older
                    // one, whose turn has ended.
                    waiting = Some(job);
                    continue;
                }
                Work::Act(job) => self.run(job),
                Work::HandBack => {
                    if let Some(job) = waiting.take() {
                        self.run(job);
                    }
                }
                Work::StartRecording { url, reply } => {
                    let result = self.begin_recording(url.as_deref());
                    let _ = reply.send(result);
                }
            }
        }
        if let Some(mut chrome) = self.chrome.take() {
            chrome.stop();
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
            chrome.stop();
        }
        if self.chrome.is_none() {
            self.chrome = Some(self.launch()?);
        }
        let chrome = self.chrome.as_mut().expect("launched above");
        let page = match chrome.page() {
            Ok(page) => page,
            Err(_) => {
                chrome.reset_page();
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
            chrome.stop();
        }
        if self.chrome.is_none() {
            self.chrome = Some(self.launch()?);
        }
        let chrome = self.chrome.as_mut().expect("launched above");
        // The page may have been closed by the user: then another is found or opened, once.
        let page = match chrome.page() {
            Ok(page) => page,
            Err(_) => {
                chrome.reset_page();
                chrome.page()?
            }
        };
        chrome.act(&page, action, secrets)
    }

    fn launch(&self) -> Result<Chrome, String> {
        let program = program().ok_or(
            "No Chrome or Chromium is installed in /Applications, so there is no browser. Bate does not install one.",
        )?;
        crate::sys::create_private_dir(&self.profile)
            .map_err(|e| format!("cannot make the browser's folder: {e}"))?;
        // Until Chrome has its ends and they are closed here, no other program may start:
        // it would keep them, and with them the whole browser.
        let spawning = crate::sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (chrome_in, to_chrome) = pipe().map_err(|e| e.to_string())?;
        let (from_chrome, chrome_out) = pipe().map_err(|e| e.to_string())?;
        let mut command = Command::new(&program);
        command
            .args(chrome_args(&self.profile, self.proxy))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (fd_in, fd_out) = (chrome_in.as_raw_fd(), chrome_out.as_raw_fd());
        // SAFETY: only async-signal-safe calls between fork and exec; `chrome_in` and
        // `chrome_out` remain open in the parent until `command.spawn()` returns.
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
        // Close the child's ends before releasing `SPAWN` so no other spawn can observe them.
        drop(chrome_in);
        drop(chrome_out);
        drop(spawning);
        let child = spawned.map_err(|e| format!("cannot start {}: {e}", program.display()))?;
        let (to, from) = (File::from(to_chrome), File::from(from_chrome));
        let mut chrome = Chrome::from_pipes(
            child,
            to,
            from,
            self.taken.clone(),
            self.recording.clone(),
            self.steps.clone(),
            self.tx.clone(),
            self.bot.clone(),
        );
        // No downloads: Chrome is not kept to the bot's folder, and would write wherever the
        // folder's links point.
        let kept = chrome.call(
            None,
            "Browser.setDownloadBehavior",
            json!({"behavior": "deny"}),
        );
        if let Err(e) = kept {
            chrome.stop();
            return Err(format!("the browser did not start: {e}"));
        }
        Ok(chrome)
    }
}

/// A pipe whose ends are closed in any program this one starts.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh descriptors just made by `pipe`; wrapped immediately so any early exit
    // closes them automatically.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [read.as_raw_fd(), write.as_raw_fd()] {
        // SAFETY: descriptor owned above.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // Read end, write end.
    Ok((read, write))
}

fn gone(n: u32) -> String {
    format!("There is no element {n} on the page now: look again.")
}

impl Chrome {
    #[allow(clippy::too_many_arguments)]
    fn from_pipes(
        child: Child,
        to: File,
        from: File,
        taken: Arc<AtomicBool>,
        recording: Arc<AtomicBool>,
        steps: Arc<Mutex<Vec<RecordedStep>>>,
        tx: Sender<Msg>,
        bot: String,
    ) -> Chrome {
        let (replies_tx, replies) = mpsc::channel();
        let gone = Arc::new(AtomicBool::new(false));
        let acting = Arc::new(AtomicBool::new(false));
        let world = Arc::new(Mutex::new(WorldState::default()));
        let (ended, quiet, world_events) = (gone.clone(), acting.clone(), world.clone());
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
                } else if message.get("id").is_some() {
                    if replies_tx.send(message).is_err() {
                        return;
                    }
                } else {
                    world_events
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .on_event(&message);
                }
            }
        });
        Chrome {
            child,
            to,
            replies,
            gone,
            next: 0,
            page: None,
            world,
            acting,
        }
    }

    /// Ends Chrome and every helper/renderer child in its process group.
    fn stop(&mut self) {
        kill_process_group(&mut self.child);
    }

    /// Clears the attached page session and its cached isolated world so `page()` reattaches.
    fn reset_page(&mut self) {
        self.page = None;
        self.world
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset(None);
    }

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
            self.eval(&page, "1")?;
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
        self.world
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset(Some(page.clone()));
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
        let context = self.world_context(&page)?;
        self.call(
            session,
            "Runtime.evaluate",
            json!({"expression": WATCH, "contextId": context}),
        )?;
        self.page = Some(page.clone());
        Ok(page)
    }

    /// Resolves the main frame's `WORLD` isolated-world `contextId`, creating it lazily once per
    /// document if no `Runtime.executionContextCreated` event has populated it yet.
    fn world_context(&mut self, page: &str) -> Result<i64, String> {
        {
            let world = self.world.lock().unwrap_or_else(|e| e.into_inner());
            if world.session.as_deref() == Some(page)
                && let Some(id) = world.context_id
            {
                return Ok(id);
            }
        }
        let tree = self.call(Some(page), "Page.getFrameTree", json!({}))?;
        let frame = tree["frameTree"]["frame"]["id"]
            .as_str()
            .ok_or("the page has no main frame")?
            .to_owned();
        {
            let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
            if world.session.as_deref() == Some(page) {
                if world.main_frame.as_deref() != Some(frame.as_str()) {
                    world.main_frame = Some(frame.clone());
                    world.context_id = None;
                } else if let Some(id) = world.context_id {
                    return Ok(id);
                }
            }
        }
        let created = self.call(
            Some(page),
            "Page.createIsolatedWorld",
            json!({"frameId": frame, "worldName": WORLD, "grantUniveralAccess": false}),
        )?;
        let context_id = created["executionContextId"]
            .as_i64()
            .ok_or("the page did not return an isolated world")?;
        let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        if world.session.as_deref() == Some(page) {
            world.main_frame = Some(frame);
            world.context_id = Some(context_id);
        }
        Ok(context_id)
    }

    fn invalidate_world(&self, page: &str, context_id: i64) {
        let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        if world.session.as_deref() == Some(page) && world.context_id == Some(context_id) {
            world.context_id = None;
        }
    }

    /// Runs `script` in the page's isolated world (`WORLD`); gives what it returns.
    fn eval(&mut self, page: &str, script: &str) -> Result<Value, String> {
        let mut context_id = self.world_context(page)?;
        let result = match self.call(
            Some(page),
            "Runtime.evaluate",
            json!({
                "expression": script,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        ) {
            Ok(result) => result,
            Err(err) if err.contains("Cannot find context") => {
                // Navigation raced with the cached context before evaluation began: re-resolve once.
                self.invalidate_world(page, context_id);
                context_id = self.world_context(page)?;
                self.call(
                    Some(page),
                    "Runtime.evaluate",
                    json!({
                        "expression": script,
                        "contextId": context_id,
                        "returnByValue": true,
                        "awaitPromise": true,
                    }),
                )?
            }
            Err(err) => {
                if err.contains("Execution context was destroyed") {
                    self.invalidate_world(page, context_id);
                }
                return Err(err);
            }
        };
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

    fn act(&mut self, page: &str, action: &Action, secrets: &[Secret]) -> Result<String, String> {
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
                value: "s3cr3t-pass!".into(),
            },
            Secret {
                name: "api_key".into(),
                site: "api.example.com".into(),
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
    fn chrome_args_blocks_dns_leak_only_when_proxied() {
        let dir = Path::new("/tmp/bate-profile");
        let plain: Vec<String> = chrome_args(dir, None)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(plain.contains(&"--user-data-dir=/tmp/bate-profile".to_owned()));
        assert!(plain.contains(&"--remote-debugging-pipe".to_owned()));
        assert!(plain.contains(&"--no-first-run".to_owned()));
        assert!(plain.contains(&"--no-default-browser-check".to_owned()));
        assert_eq!(plain.last().map(String::as_str), Some("about:blank"));
        assert!(!plain.iter().any(|a| a.starts_with("--proxy-server=")));
        assert!(
            !plain
                .iter()
                .any(|a| a.starts_with("--host-resolver-rules="))
        );

        let proxied: Vec<String> = chrome_args(dir, Some(43210))
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(proxied.contains(&"--proxy-server=http://127.0.0.1:43210".to_owned()));
        assert!(proxied.contains(&"--proxy-bypass-list=<-loopback>".to_owned()));
        assert!(
            proxied
                .contains(&"--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_owned())
        );
        assert!(
            proxied
                .contains(&"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned())
        );
        assert_eq!(proxied.last().map(String::as_str), Some("about:blank"));
    }

    #[test]
    fn pipe_returns_cloexec_owned_fds_that_close_on_drop() {
        let (read_fd, write_fd) = pipe().unwrap();
        // SAFETY: descriptors are owned and open.
        let read_flags = unsafe { libc::fcntl(read_fd.as_raw_fd(), libc::F_GETFD) };
        let write_flags = unsafe { libc::fcntl(write_fd.as_raw_fd(), libc::F_GETFD) };
        assert!(read_flags >= 0 && (read_flags & libc::FD_CLOEXEC) != 0);
        assert!(write_flags >= 0 && (write_flags & libc::FD_CLOEXEC) != 0);

        let mut reader = File::from(read_fd);
        let mut writer = File::from(write_fd);
        writer.write_all(b"ok").unwrap();
        drop(writer);

        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"ok");

        // Dropping an `OwnedFd` write end without converting to `File` closes the FD immediately.
        let (read_fd2, write_fd2) = pipe().unwrap();
        let mut reader2 = File::from(read_fd2);
        drop(write_fd2);
        let mut byte = [0u8; 1];
        assert_eq!(reader2.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn profile_dir_is_created_with_mode_0700() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "bate-browser-profile-{}",
            crate::sys::random_hex(8)
        ));
        let dir = profile(&root, "bot-a");
        crate::sys::create_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        // Existing looser permissions are tightened back to 0700.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        crate::sys::create_private_dir(&dir).unwrap();
        let tightened = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(tightened, 0o700);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn world_state_tracks_main_frame_isolated_world_only() {
        let mut state = WorldState::default();
        state.reset(Some("s1".into()));
        state.main_frame = Some("f1".into());

        // Main world, wrong session, and subframe isolated worlds are ignored.
        for ignored in [
            json!({
                "method": "Runtime.executionContextCreated",
                "sessionId": "s1",
                "params": {"context": {"id": 1, "name": "", "auxData": {"isDefault": true, "frameId": "f1"}}}
            }),
            json!({
                "method": "Runtime.executionContextCreated",
                "sessionId": "s2",
                "params": {"context": {"id": 2, "name": WORLD, "auxData": {"isDefault": false, "frameId": "f1"}}}
            }),
            json!({
                "method": "Runtime.executionContextCreated",
                "sessionId": "s1",
                "params": {"context": {"id": 3, "name": WORLD, "auxData": {"isDefault": false, "frameId": "iframe-1"}}}
            }),
        ] {
            state.on_event(&ignored);
            assert_eq!(state.context_id, None, "{ignored}");
        }

        // Main-frame `WORLD` isolated world is cached.
        state.on_event(&json!({
            "method": "Runtime.executionContextCreated",
            "sessionId": "s1",
            "params": {"context": {"id": 7, "name": WORLD, "auxData": {"isDefault": false, "frameId": "f1"}}}
        }));
        assert_eq!(state.context_id, Some(7));

        // Destroying another context leaves the cached one intact.
        state.on_event(&json!({
            "method": "Runtime.executionContextDestroyed",
            "sessionId": "s1",
            "params": {"executionContextId": 99}
        }));
        assert_eq!(state.context_id, Some(7));

        // Destroying the cached context clears it.
        state.on_event(&json!({
            "method": "Runtime.executionContextDestroyed",
            "sessionId": "s1",
            "params": {"executionContextId": 7}
        }));
        assert_eq!(state.context_id, None);

        // `executionContextsCleared` clears a newer cached context.
        state.on_event(&json!({
            "method": "Runtime.executionContextCreated",
            "sessionId": "s1",
            "params": {"context": {"id": 11, "name": WORLD, "auxData": {"isDefault": false, "frameId": "f1"}}}
        }));
        assert_eq!(state.context_id, Some(11));
        state.on_event(&json!({
            "method": "Runtime.executionContextsCleared",
            "sessionId": "s1",
            "params": {}
        }));
        assert_eq!(state.context_id, None);

        // Subframe navigation does not replace `main_frame`, main-frame navigation updates it.
        state.context_id = Some(15);
        state.on_event(&json!({
            "method": "Page.frameNavigated",
            "sessionId": "s1",
            "params": {"frame": {"id": "iframe-2", "parentId": "f1"}}
        }));
        assert_eq!(state.main_frame.as_deref(), Some("f1"));
        assert_eq!(state.context_id, Some(15));

        state.on_event(&json!({
            "method": "Page.frameNavigated",
            "sessionId": "s1",
            "params": {"frame": {"id": "f2"}}
        }));
        assert_eq!(state.main_frame.as_deref(), Some("f2"));
        assert_eq!(state.context_id, None);
    }

    #[test]
    fn eval_reuses_isolated_world_tracks_navigation_and_retries_stale_context() {
        let (mock_in, to_chrome) = pipe().unwrap();
        let (from_chrome, mock_out) = pipe().unwrap();
        let child = Command::new("/bin/sleep")
            .arg("60")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut chrome = Chrome::from_pipes(
            child,
            File::from(to_chrome),
            File::from(from_chrome),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(Vec::new())),
            tx,
            "bot".into(),
        );

        let mock = thread::spawn(move || {
            let mut reader = BufReader::new(File::from(mock_in));
            let mut writer = File::from(mock_out);
            let mut send = |value: Value| {
                let mut bytes = value.to_string().into_bytes();
                bytes.push(0);
                writer.write_all(&bytes).unwrap();
            };
            let mut log = Vec::new();
            let mut next_world = 10_i64;
            let mut stale_once = true;
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(0, &mut buf) {
                    Ok(n) if n > 0 && buf.last() == Some(&0) => {}
                    _ => break,
                }
                let msg: Value = serde_json::from_slice(&buf[..buf.len() - 1]).unwrap();
                log.push(msg.clone());
                let id = msg["id"].clone();
                match msg["method"].as_str() {
                    Some("Target.getTargets") => {
                        send(
                            json!({"id": id, "result": {"targetInfos": [{"targetId": "t1", "type": "page"}]}}),
                        );
                    }
                    Some("Target.attachToTarget") => {
                        send(json!({"id": id, "result": {"sessionId": "s1"}}));
                    }
                    Some("Page.getFrameTree") => {
                        send(json!({"id": id, "result": {"frameTree": {"frame": {"id": "f1"}}}}));
                    }
                    Some("Page.createIsolatedWorld") => {
                        let ctx = next_world;
                        next_world += 10;
                        send(json!({"id": id, "result": {"executionContextId": ctx}}));
                    }
                    Some("Page.navigate") => {
                        send(json!({
                            "method": "Runtime.executionContextsCleared",
                            "sessionId": "s1",
                            "params": {}
                        }));
                        send(json!({
                            "method": "Runtime.executionContextCreated",
                            "sessionId": "s1",
                            "params": {"context": {"id": 42, "name": WORLD, "auxData": {"isDefault": false, "frameId": "f1"}}}
                        }));
                        send(json!({"id": id, "result": {}}));
                    }
                    Some("Runtime.evaluate") => {
                        let expr = msg["params"]["expression"].as_str().unwrap_or("");
                        let ctx = msg["params"]["contextId"].as_i64();
                        if expr == "stale" && ctx == Some(42) && stale_once {
                            stale_once = false;
                            send(
                                json!({"id": id, "error": {"message": "Cannot find context with specified id"}}),
                            );
                        } else {
                            send(json!({"id": id, "result": {"result": {"value": ctx}}}));
                        }
                    }
                    _ => {
                        send(json!({"id": id, "result": {}}));
                    }
                }
            }
            log
        });

        let page = chrome.page().unwrap();
        assert_eq!(page, "s1");

        // Two consecutive `eval()` calls reuse the same isolated world (`10`) without recreating it.
        assert_eq!(chrome.eval(&page, "first").unwrap(), json!(10));
        assert_eq!(chrome.eval(&page, "second").unwrap(), json!(10));

        // Navigation updates the cached world via CDP events (`42`) without `createIsolatedWorld`.
        chrome
            .call(
                Some(&page),
                "Page.navigate",
                json!({"url": "https://example.com"}),
            )
            .unwrap();
        assert_eq!(chrome.eval(&page, "after-nav").unwrap(), json!(42));

        // A stale context race (`Cannot find context`) invalidates, re-resolves (`20`), and retries.
        assert_eq!(chrome.eval(&page, "stale").unwrap(), json!(20));
        assert_eq!(chrome.eval(&page, "after-retry").unwrap(), json!(20));

        drop(chrome);
        let log = mock.join().unwrap();
        let created: Vec<&Value> = log
            .iter()
            .filter(|m| m["method"] == "Page.createIsolatedWorld")
            .collect();
        assert_eq!(created.len(), 2, "{created:?}");
        for req in &created {
            assert_eq!(req["params"]["frameId"], "f1");
            assert_eq!(req["params"]["worldName"], WORLD);
            assert_eq!(req["params"]["grantUniveralAccess"], false);
        }
        // Every `Runtime.evaluate` call carried an explicit isolated-world `contextId`.
        for eval_req in log.iter().filter(|m| m["method"] == "Runtime.evaluate") {
            assert!(
                eval_req["params"]["contextId"].as_i64().is_some(),
                "missing contextId: {eval_req}"
            );
        }
    }

    #[test]
    fn kill_process_group_terminates_descendant_processes() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 60 & echo $!; wait"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild: libc::pid_t = line.trim().parse().unwrap();
        assert!(grandchild > 0);
        // SAFETY: signal 0 only checks whether `grandchild` exists.
        assert_eq!(unsafe { libc::kill(grandchild, 0) }, 0);

        kill_process_group(&mut child);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        // SAFETY: signal 0 only checks whether `grandchild` still exists.
        while unsafe { libc::kill(grandchild, 0) } == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "descendant process {grandchild} survived kill_process_group"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}
