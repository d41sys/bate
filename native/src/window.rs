//! The program: a weft window over [`App`], its launch, and the headless runs of a picture and a
//! script, which talk to a made-up service ([`fixture`](crate::fixture)) instead of the real one.
//!
//! # Waking the window
//!
//! The connection to the service runs on a thread of its own (`bridge`). When a line comes to an
//! empty inbox the thread sends weft's `Proxy` a job that takes the lines in ([`App::take_in`]);
//! the proxy wakes the window. Nothing polls: a window the service says nothing to draws no frame.

use crate::app::{self, App, COMPOSER};
use crate::bridge::Bridge;
use crate::fixture::{Data, Fixture};
use crate::nav::{self, Shortcut};
use crate::system::Quiet;
use crate::tokens;
use crate::view::view;
use crate::zone::Zone;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use weft::script::{self, Options};
use weft::{Act, Args, Cx, El, KeyEvent, Runtime, Scheme};
use weft_platform::Scene;

/// The window's size when it opens, in logical px.
const SIZE: (f32, f32) = (1180.0, 760.0);
/// How long a picture or a test waits for the service to say what it waits for.
const SETTLE_LIMIT: Duration = Duration::from_secs(30);

/// What a runtime of the window needs before it runs: Bate's theme for each appearance (the
/// system's changes, a script's `dark on` and the host's `set_dark` pick from them), the
/// bridge's lines through the runtime's `Proxy` (which the files, the voice and the panel use
/// too), and the keys of the whole window.
pub fn prepare(rt: &mut Runtime<App>) {
    rt.set_themes(tokens::theme(Scheme::Light), tokens::theme(Scheme::Dark));
    let proxy = rt.proxy();
    rt.state().set_proxy(proxy.clone());
    rt.state().bridge().on_lines(move || {
        proxy.send(|app: &mut App, act| app.take_in(act));
    });
    rt.on_key_window(shortcut);
}

/// Escape denies the question that waits, else stops the turn that runs; ⌘Enter allows the
/// question once; ⌘1 to ⌘9, ⌘[ and ⌘] open a bot. Keys that nothing in the window took come
/// here, with the message box focused or not.
fn shortcut(app: &mut App, act: &mut Act, ev: &KeyEvent) -> bool {
    if ev.key == "Escape" {
        return app.escape();
    }
    if ev.key == "Enter" && ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift {
        return app.approve();
    }
    let m = ev.mods;
    match nav::shortcut(&ev.key, m.cmd, m.ctrl, m.alt, m.shift) {
        Some(Shortcut::Bot(n)) => app.nth(n),
        Some(Shortcut::PreviousBot) => app.step(-1),
        Some(Shortcut::NextBot) => app.step(1),
        None => return false,
    }
    act.focus(COMPOSER);
    true
}

/// A runtime of the window over `app`, for a picture or a test.
pub fn runtime(app: App, size: (f32, f32), scale: f32, dark: bool) -> Runtime<App> {
    let mut rt = Runtime::new(app, view as fn(&App, &Cx) -> El<App>, size, scale, dark);
    prepare(&mut rt);
    rt
}

/// Takes in what the service sends until `done` says the window has what it wanted, waiting for
/// the service as long as it takes, up to `SETTLE_LIMIT` of silence.
pub fn wait_until(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) -> Result<(), String> {
    // The wake of a window is the proxy's: this one is a gate that the waiting thread sleeps on.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let opened = gate.clone();
    Scene::attach(
        rt,
        Arc::new(move || {
            *opened.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
            opened.1.notify_all();
        }),
    );
    loop {
        rt.run_proxied();
        if done(rt.state()) {
            return Ok(());
        }
        let (lock, wake) = &*gate;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (mut woken, over) = wake
            .wait_timeout_while(guard, SETTLE_LIMIT, |woken| !*woken)
            .unwrap_or_else(|e| e.into_inner());
        if over.timed_out() {
            return Err("the service did not say what the window waited for".to_owned());
        }
        *woken = false;
    }
}

/// `wait_until`, for a test: it fails when the service does not say it.
pub fn settle(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
    if let Err(e) = wait_until(rt, done) {
        panic!("{e}");
    }
}

/// Settled as a picture is: the bots and projects are listed, the open conversation is in and the
/// service has answered everything it was asked.
pub fn picture_ready(app: &App) -> bool {
    app.state.loaded
        && !app.state.bots.is_empty()
        && !app.state.projects.is_empty()
        && app.state.idle()
}

/// What the program was asked for, past the flags weft reads.
struct Asked {
    /// A made-up conversation of this many messages, to measure.
    messages: Option<usize>,
    /// The made-up service, though nothing else asks for it.
    fixture: bool,
    /// A made-up world in which a bot asks for a secret.
    secret: bool,
    rest: Vec<String>,
}

fn ask(args: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let mut asked = Asked {
        messages: None,
        fixture: false,
        secret: false,
        rest: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => asked.fixture = true,
            "--secret" => asked.secret = true,
            "--messages" => {
                let n = args.next().ok_or("--messages needs a number")?;
                asked.messages = Some(
                    n.parse()
                        .map_err(|_| format!("--messages wants a number, got `{n}`"))?,
                );
            }
            _ => asked.rest.push(arg),
        }
    }
    Ok(asked)
}

/// Where the goldens of a script in `dir/name.weft` are, unless asked: `tests/snapshots` beside `dir`.
fn default_snapshots(script: &Path) -> PathBuf {
    let dir = script.parent().unwrap_or(Path::new(""));
    dir.join("..").join("tests").join("snapshots")
}

/// The program.
///
/// - no flag: the window, on the real service;
/// - `--fixture`: the window, on a made-up service;
/// - `--snap out.png` and `--tree`, with no `--fixture`: one picture of the real service, of the
///   first bot in the sidebar's order that has something to show (it lists and opens, and sends
///   nothing else);
/// - `--script file.weft`, and `--snap` or `--tree` with `--fixture` or `--messages`: as weft takes
///   them, on a made-up service with the sample conversation of `b1` open, so that what they make
///   is the same each time (a script presses things, which the real service must not feel);
/// - `--messages N`: the made-up conversation has N messages more;
/// - `--secret`: in the made-up world Bram asks for a secret too.
pub fn main(args: impl IntoIterator<Item = String>) -> Result<(), String> {
    let asked = ask(args)?;
    let args = Args::parse(asked.rest)?;
    let size = args.size.unwrap_or(SIZE);
    let made_up =
        asked.fixture || asked.messages.is_some() || asked.secret || args.script.is_some();
    let data = || {
        if asked.secret {
            Data::with_secret()
        } else {
            asked.messages.map_or_else(Data::sample, Data::long)
        }
    };
    if !args.headless() {
        // The made-up service ends after the window does.
        let service = asked.fixture.then(|| Fixture::start(data()));
        let (socket, want) = match &service {
            Some(service) => (service.socket().to_path_buf(), Some("b1")),
            None => (proto::paths::socket(), None),
        };
        let app = App::new(Bridge::start(socket), Zone::Local, None, want);
        return weft::run_with("Bate", size, app, view, prepare);
    }

    if !made_up {
        return real_picture(&args, size);
    }
    let service = Fixture::start(data());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(app::picture_now()), Some("b1"));
    // A script presses things: nothing is said aloud and no panel opens.
    app.set_voice(Box::new(Quiet));
    app.set_picker(Box::new(Quiet));
    let mut rt = runtime(app, size, args.scale, args.dark);
    wait_until(&mut rt, picture_ready)?;
    rt.finish_rows();
    if let Some(path) = &args.script {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let snapshots = args
            .snapshots
            .clone()
            .unwrap_or_else(|| default_snapshots(path));
        let options = Options::from_env(path.display().to_string(), snapshots);
        if let Err(e) = run_script(&mut rt, &source, &options) {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    output(&mut rt, &args)
}

/// Runs a script of weft's. A line that is only `wait` is this window's own: the script cannot see
/// the service, so there the window takes in what it says until it has answered everything the
/// window asked, and a script that pressed something that asks for a conversation or a list goes
/// on from there, the same on every run. The lines keep their numbers in what an error says.
fn run_script(rt: &mut Runtime<App>, source: &str, options: &Options) -> Result<(), String> {
    let mut chunk = String::new();
    let run = |rt: &mut Runtime<App>, chunk: &str| {
        script::run(rt, chunk, options)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    for line in source.lines() {
        if line.trim() == "wait" {
            run(rt, &chunk)?;
            wait_until(rt, picture_ready)?;
            rt.finish_rows();
            chunk = "\n".repeat(chunk.matches('\n').count() + 1);
        } else {
            chunk.push_str(line);
            chunk.push('\n');
        }
    }
    run(rt, &chunk)
}

/// `--snap` and `--tree` of what the runtime shows.
fn output(rt: &mut Runtime<App>, args: &Args) -> Result<(), String> {
    if args.tree {
        let text = serde_json::to_string_pretty(&rt.tree())
            .map_err(|e| format!("cannot print the tree: {e}"))?;
        println!("{text}");
    }
    if let Some(path) = &args.snap {
        let image = rt.snapshot()?;
        std::fs::write(path, weft_gfx::encode_png(&image))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// A picture of the real service: the bots are listed and opened in the sidebar's order until one
/// has something to show. Nothing else is asked of the service, and nothing is pressed.
fn real_picture(args: &Args, size: (f32, f32)) -> Result<(), String> {
    if args.script.is_some() {
        return Err("a script runs on the made-up service only".to_owned());
    }
    let bridge = Bridge::start(proto::paths::socket());
    let app = App::new(bridge, Zone::Local, None, None);
    let mut rt = runtime(app, size, args.scale, args.dark);
    // Both lists first: the first bot of the sidebar is not known before the projects are.
    wait_until(&mut rt, |a| a.connected() && a.state.listed)
        .map_err(|e| format!("{e} (is the service running?)"))?;
    // The sidebar's bots in turn (opening is only reading) until one has something to show.
    for n in 1..=rt.state().state.bots.len() {
        rt.update(|app, _| app.nth(n));
        wait_until(&mut rt, |a| a.state.loaded)?;
        if !rt.state().shown.is_empty() {
            break;
        }
    }
    rt.finish_rows();
    let app = rt.state();
    eprintln!(
        "native: {} bots, {} projects; opened {}: {} messages and lines drawn",
        app.state.bots.len(),
        app.state.projects.len(),
        app.bot().map_or("nothing", |b| b.name.as_str()),
        app.shown.len()
    );
    output(&mut rt, args)
}
