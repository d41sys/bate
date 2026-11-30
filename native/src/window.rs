//! The program: a weft window over [`App`], its launch, and the headless runs of a picture and a
//! script, which talk to a made-up service ([`fixture`](crate::fixture)) instead of the real one.
//!
//! # Waking the window
//!
//! The connection to the service runs on a thread of its own (`bridge`) and weft has no way for
//! a thread to wake a window or to change what a window holds. [`Host`] is the smallest seam
//! that works with weft as it is: it wraps the runtime as the window's scene, asks the window for
//! a frame every `POLL` seconds, and at the start of each frame, when a line waits in the bridge,
//! presses the view's hidden `WAKE` element, whose handler takes in the lines. An idle window
//! costs a frame (that draws nothing new) a tenth of a second; one with a turn running, a third
//! of that.

use crate::app::{self, App, WAKE};
use crate::bridge::Bridge;
use crate::fixture::{Data, Fixture};
use crate::tokens;
use crate::view::view;
use crate::zone::Zone;
use std::ops::Range;
use std::path::{Path, PathBuf};
use weft::script::{self, Options};
use weft::{Args, Cursor, Cx, DisplayList, El, KeyEvent, Mods, Point, Rect, Runtime, Scheme, Size};
use weft_platform::Scene;
use weft_text::FontSystem;

/// The window's size when it opens, in logical px.
const SIZE: (f32, f32) = (1180.0, 760.0);
/// Seconds between the frames of a window that waits for the service, and of one in a turn.
const POLL: f32 = 0.1;
const POLL_TURN: f32 = 0.033;

fn scheme_of(dark: bool) -> Scheme {
    if dark { Scheme::Dark } else { Scheme::Light }
}

/// A runtime of the window over `app`, in Bate's theme.
pub fn runtime(app: App, size: (f32, f32), scale: f32, dark: bool) -> Runtime<App> {
    let mut rt = Runtime::new(app, view as fn(&App, &Cx) -> El<App>, size, scale, dark);
    rt.set_theme(tokens::theme(scheme_of(dark)));
    rt
}

/// Takes in what the service has sent, if anything: true when something was.
pub fn take_in(rt: &mut Runtime<App>) -> bool {
    let waiting = rt.state().ready();
    if waiting {
        rt.press_key(WAKE);
    }
    waiting
}

/// Takes in what the service sends until `done` says the window has what it wanted, waiting for
/// the service as long as it takes.
pub fn settle(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
    loop {
        while take_in(rt) {}
        if done(rt.state()) {
            return;
        }
        assert!(
            rt.state().bridge().wait_line(),
            "the bridge stopped before the window had what it waited for"
        );
    }
}

/// Settled as a picture is: the bots and projects are listed and the open conversation is in.
pub fn picture_ready(app: &App) -> bool {
    app.state.loaded && !app.state.bots.is_empty() && !app.state.projects.is_empty()
}

/// The window's scene: the runtime, plus the seam of the module's doc.
pub struct Host {
    rt: Runtime<App>,
    /// The made-up service of a window that is shown against one: it ends with the window.
    _service: Option<Fixture>,
}

impl Host {
    pub fn new(rt: Runtime<App>, service: Option<Fixture>) -> Host {
        Host {
            rt,
            _service: service,
        }
    }
}

impl Scene for Host {
    fn resize(&mut self, size: Size, scale: f32) {
        Scene::resize(&mut self.rt, size, scale);
    }

    fn set_dark(&mut self, dark: bool) {
        Scene::set_dark(&mut self.rt, dark);
        // The runtime puts its own theme in when the appearance changes: Bate's goes back.
        self.rt.set_theme(tokens::theme(scheme_of(dark)));
    }

    fn set_reduced_motion(&mut self, reduced: bool) {
        Scene::set_reduced_motion(&mut self.rt, reduced);
    }

    fn pointer_move(&mut self, at: Point) {
        Scene::pointer_move(&mut self.rt, at);
    }

    fn pointer_leave(&mut self) {
        Scene::pointer_leave(&mut self.rt);
    }

    fn pointer_down(&mut self, at: Point, clicks: u8, mods: Mods) {
        Scene::pointer_down(&mut self.rt, at, clicks, mods);
    }

    fn pointer_up(&mut self, at: Point) {
        Scene::pointer_up(&mut self.rt, at);
    }

    fn wheel(&mut self, at: Point, dx: f32, dy: f32) {
        Scene::wheel(&mut self.rt, at, dx, dy);
    }

    fn key_down(&mut self, key: &KeyEvent) {
        Scene::key_down(&mut self.rt, key);
    }

    fn cursor(&self) -> Cursor {
        Scene::cursor(&self.rt)
    }

    fn is_dirty(&self) -> bool {
        Scene::is_dirty(&self.rt)
    }

    /// Always: the window has to look for the service's lines, so it must be asked for frames.
    fn is_animating(&self) -> bool {
        true
    }

    fn frame_delay(&self) -> Option<f32> {
        if self.rt.is_moving() {
            return None;
        }
        let poll = if self.rt.state().working() {
            POLL_TURN
        } else {
            POLL
        };
        Some(self.rt.blink_delay().map_or(poll, |blink| blink.min(poll)))
    }

    fn advance(&mut self, seconds: f32) {
        Scene::advance(&mut self.rt, seconds);
    }

    fn ime_selected_range(&mut self) -> Option<Range<usize>> {
        Scene::ime_selected_range(&mut self.rt)
    }

    fn ime_marked_range(&mut self) -> Option<Range<usize>> {
        Scene::ime_marked_range(&mut self.rt)
    }

    fn ime_text(&mut self, range: Range<usize>) -> Option<(String, Range<usize>)> {
        Scene::ime_text(&mut self.rt, range)
    }

    fn ime_rect(&mut self, range: Range<usize>) -> Option<Rect> {
        Scene::ime_rect(&mut self.rt, range)
    }

    fn ime_index_at(&mut self, at: Point) -> Option<usize> {
        Scene::ime_index_at(&mut self.rt, at)
    }

    fn ime_marked(&mut self, text: &str, selected: Range<usize>, replace: Option<Range<usize>>) {
        Scene::ime_marked(&mut self.rt, text, selected, replace);
    }

    fn ime_insert(&mut self, text: &str, replace: Option<Range<usize>>) {
        Scene::ime_insert(&mut self.rt, text, replace);
    }

    fn ime_unmark(&mut self) {
        Scene::ime_unmark(&mut self.rt);
    }

    fn ime_command(&mut self, selector: &str) -> bool {
        Scene::ime_command(&mut self.rt, selector)
    }

    fn ime_cursor_rect(&mut self) -> Option<Rect> {
        Scene::ime_cursor_rect(&mut self.rt)
    }

    fn a11y_set_active(&mut self, active: bool) {
        Scene::a11y_set_active(&mut self.rt, active);
    }

    fn a11y_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        Scene::a11y_tree(&mut self.rt)
    }

    fn a11y_update(&mut self) -> Option<accesskit::TreeUpdate> {
        Scene::a11y_update(&mut self.rt)
    }

    fn a11y_action(&mut self, request: accesskit::ActionRequest) {
        Scene::a11y_action(&mut self.rt, request);
    }

    fn a11y_delay(&self) -> Option<f32> {
        Scene::a11y_delay(&self.rt)
    }

    /// The seam: lines that came since the last frame are taken in before it is drawn.
    fn frame(&mut self) -> (&DisplayList, &mut FontSystem) {
        take_in(&mut self.rt);
        Scene::frame(&mut self.rt)
    }
}

/// What the program was asked for, past the flags weft reads.
struct Asked {
    /// A made-up conversation of this many messages, to measure.
    messages: Option<usize>,
    /// A window against the made-up service, to look at.
    fixture: bool,
    rest: Vec<String>,
}

fn ask(args: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let mut asked = Asked {
        messages: None,
        fixture: false,
        rest: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => asked.fixture = true,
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
/// - `--snap out.png`, `--tree` and `--script file.weft` as weft takes them, always on a made-up
///   service with the sample conversation of `b1` open, so that what they make is the same each time;
/// - `--messages N`: the made-up conversation has N messages more.
pub fn main(args: impl IntoIterator<Item = String>) -> Result<(), String> {
    let asked = ask(args)?;
    let args = Args::parse(asked.rest)?;
    let size = args.size.unwrap_or(SIZE);
    let data = || asked.messages.map_or_else(Data::sample, Data::long);
    if !args.headless() {
        return if asked.fixture {
            let service = Fixture::start(data());
            let bridge = Bridge::start(service.socket().to_path_buf());
            let app = App::new(bridge, Zone::Local, None, Some("b1"));
            show(runtime(app, size, 1.0, false), Some(service), size)
        } else {
            let bridge = Bridge::start(proto::paths::socket());
            show(
                runtime(App::new(bridge, Zone::Local, None, None), size, 1.0, false),
                None,
                size,
            )
        };
    }

    let service = Fixture::start(data());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(app::picture_now()), Some("b1"));
    let mut rt = runtime(app, size, args.scale, args.dark);
    settle(&mut rt, picture_ready);
    rt.finish_rows();
    if let Some(path) = &args.script {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let snapshots = args
            .snapshots
            .clone()
            .unwrap_or_else(|| default_snapshots(path));
        let options = Options::from_env(path.display().to_string(), snapshots);
        if let Err(e) = script::run(&mut rt, &source, &options) {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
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

fn show(mut rt: Runtime<App>, service: Option<Fixture>, size: (f32, f32)) -> Result<(), String> {
    rt.use_system_clipboard();
    weft_platform::run_scene("Bate", Size::new(size.0, size.1), Host::new(rt, service))
}
