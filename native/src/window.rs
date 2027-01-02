//! The program: a weft window over [`App`], its launch, and the headless runs of a picture and a
//! script, which talk to a made-up service ([`fixture`](crate::fixture)) instead of the real one.
//!
//! # Waking the window
//!
//! The connection to the service runs on a thread of its own (`bridge`). When a line comes to an
//! empty inbox the thread sends weft's `Proxy` a job that takes the lines in ([`App::take_in`]);
//! the proxy wakes the window. Nothing polls: a window the service says nothing to draws a frame
//! only for the minute's tick of its view (`App::tick`).

use crate::app::{self, App, COMPOSER, Screen};
use crate::bridge::Bridge;
use crate::fixture::{Data, Fixture};
use crate::palette::covered;
use crate::system::Quiet;
use crate::tokens;
use crate::view::view;
use crate::zone::Zone;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};
use weft::script::{self, Options};
use weft::{Act, Args, Cx, El, FontSystem, KeyEvent, Runtime, Scheme, Shortcuts, Window};
use weft_platform::Scene;

/// The window's size when it opens, in logical px.
const SIZE: (f32, f32) = (1180.0, 760.0);
/// What weft is asked for so that the window's own buttons are in the middle of the sidebar's first
/// bar. weft makes the system's bar this and a button high, and AppKit keeps a button 9 px over
/// that bar's foot, so this is not the distance from the top: that is 9 px less.
const BUTTONS_Y: f32 = tokens::WINDOW_BAR_H / 2.0 + 2.0;
/// How long a picture or a test waits for the service to say what it waits for.
const SETTLE_LIMIT: Duration = Duration::from_secs(30);

/// What a runtime of the window needs before it runs: Bate's theme for each appearance (the
/// system's changes, a script's `dark on` and the host's `set_dark` pick from them), the
/// bridge's lines through the runtime's `Proxy` (which the files and the voice use too), the
/// answers of the file panels, the keys of the whole window, and, for the window that is the
/// program's first, the application around it: its menu bar and status item (`menus`), and that
/// it runs on with no window, as the web-view window's does, until Quit. Only the first window's
/// runtime is asked for those.
pub fn prepare(rt: &mut Runtime<App>) {
    rt.set_themes(tokens::theme(Scheme::Light), tokens::theme(Scheme::Dark));
    chosen_look(rt);
    // The content runs under the window's own buttons, which stand on the sidebar's first bar, in
    // the middle of its height.
    let options = rt.window_options().clone();
    rt.set_window_options(
        options
            .full_size_content()
            // Settings and a few bots are in sight however low the window is.
            .min_size(480.0, 480.0)
            .traffic_lights(tokens::SPACE_4 + tokens::SPACE_1, BUTTONS_Y),
    );
    rt.set_menu_bar(crate::menus::bar);
    rt.set_tray(crate::menus::tray);
    rt.set_keep_running(true);
    let proxy = rt.proxy();
    rt.state().set_proxy(proxy.clone());
    rt.state().join_windows(proxy.clone());
    rt.state().bridge().on_lines(move || {
        proxy.send(|app: &mut App, act| app.take_in(act));
    });
    // A window made wide has its sidebar back, and does not open it over itself when narrowed.
    rt.on_window_state(|app: &mut App, _, window| {
        if window.size.w >= crate::tokens::DRAWER_W {
            app.drawer = false;
        }
        app.side.fit(window.size.w);
        app.shell.focused = window.focused;
        app.maybe_mark_seen();
    });
    // The first window is there still when it is closed, and nobody sits at it.
    rt.on_close_request(|app: &mut App, _| {
        app.shell.focused = false;
        crate::talk_back::shut(app);
        true
    });
    rt.on_file_choice(|app: &mut App, _, choice| app.file_chosen(choice));
    rt.on_quit(crate::meeting::may_quit);
    rt.set_shortcuts(shortcuts());
    rt.on_key_window(key);
}

/// The colours the person chose, for a runtime that opens: macOS's own need no asking, so a
/// picture or a test keeps the ones it was made in.
pub(crate) fn chosen_look(rt: &mut Runtime<App>) {
    let look = rt.state().settings.look;
    if look != crate::settings::Look::System {
        rt.set_scheme(look.choice());
    }
}

/// Draws every window of the program in the colours chosen now, this one at once.
pub(crate) fn repaint(app: &App, act: &mut Act) {
    let paint = |app: &App, act: &mut Act| {
        act.set_scheme(app.settings.look.choice());
        act.set_themes(tokens::theme(Scheme::Light), tokens::theme(Scheme::Dark));
    };
    paint(app, act);
    let look = app.settings.look;
    app.tell_windows(move |app, act| {
        app.settings.look = look;
        paint(app, act);
    });
}

/// The chords of the window (`nav.ts`, the page's `shortcut`): ⌘1 to ⌘9 and ⌘[ and ⌘] (or ⌃Tab
/// and ⇧⌃Tab) open a bot, ⌘F finds in the conversation, ⌘J asks aside, ⌘, opens Settings, ⌘Z takes back what was archived last while the conversations are listed, ⌘K the palette, ⌘N
/// the page for a new bot and ⇧⌘N another window; ⌘+, ⌘- and ⌘0 set how large a chat's words are. A bot that is opened by a key has the focus in
/// its message box. Behind a sheet that is open none of them does anything.
fn shortcuts() -> Shortcuts<App> {
    let open = |app: &mut App, act: &mut Act, to: &dyn Fn(&mut App)| {
        if covered(app) {
            return;
        }
        to(app);
        if app.screen.of_bot() {
            act.focus(COMPOSER);
        }
    };
    let mut table = Shortcuts::new()
        .bind("mod+[", "previous-bot", move |app, act| {
            open(app, act, &|a| a.step(-1))
        })
        .bind("mod+]", "next-bot", move |app, act| {
            open(app, act, &|a| a.step(1))
        })
        .bind("ctrl+shift+tab", "previous-bot-tab", move |app, act| {
            open(app, act, &|a| a.step(-1))
        })
        .bind("ctrl+tab", "next-bot-tab", move |app, act| {
            open(app, act, &|a| a.step(1))
        })
        .bind("mod+f", "find", |app, act| {
            if !covered(app) {
                app.show(act);
                crate::talk::open_find(app, act);
            }
        })
        .bind("mod+j", "ask-aside", |app, act| {
            if !covered(app) {
                app.show(act);
                crate::talk::open_aside(app, act);
            }
        })
        .bind("mod+,", "settings", |app, act| {
            if !covered(app) {
                app.show(act);
                app.go(Screen::Settings);
            }
        })
        .bind("mod+k", "palette", |app, act| {
            app.show(act);
            crate::palette::open(app)
        })
        .bind("mod+z", "undo-archive", |app, _| crate::archive::undo(app))
        .bind("mod+n", "new-bot", |app, act| {
            if !covered(app) {
                app.show(act);
                crate::palette::new_bot(app, act);
            }
        })
        .bind("mod+plus", "bigger-text", |app, act| {
            if !covered(app) {
                crate::text_size::bigger(app, act);
            }
        })
        // The same key without Shift, where + is over =.
        .bind("mod+=", "bigger-text-plain", |app, act| {
            if !covered(app) {
                crate::text_size::bigger(app, act);
            }
        })
        .bind("mod+-", "smaller-text", |app, act| {
            if !covered(app) {
                crate::text_size::smaller(app, act);
            }
        })
        .bind("mod+0", "usual-text", |app, act| {
            if !covered(app) {
                crate::text_size::usual(app, act);
            }
        })
        .bind("mod+shift+n", "new-window", |app, act| {
            if !covered(app) {
                new_window(app, act);
            }
        });
    for n in 1..=9usize {
        table = table.bind(&format!("mod+{n}"), &format!("bot-{n}"), move |app, act| {
            open(app, act, &|a| a.nth(n))
        });
    }
    table
}

/// Escape denies the question that waits, else stops the turn that runs; ⌘Enter allows the
/// question once, but not while something is open beside the chat, where the chord may be meant for
/// what is written there: then only the message box takes it. What they do depends on what is open, so they are not in the table of
/// `shortcuts`: keys that nothing in the window took come here, with the message box focused or
/// not.
fn key(app: &mut App, _: &mut Act, ev: &KeyEvent) -> bool {
    if ev.key == "Escape" {
        return app.escape();
    }
    ev.key == "Enter"
        && ev.mods.cmd
        && !ev.mods.alt
        && !ev.mods.ctrl
        && !ev.mods.shift
        && app.screen == Screen::Chat
        && !crate::panel::covered(app)
        && app.approve()
}

/// What the window keeps for the next time, in the app's home: the comments on a bot's changes
/// and the lines the palette picked last.
fn keep(app: &mut App) {
    let home = proto::paths::home().join("window");
    app.changes.keep_in(home.join("comments"));
    app.palette.keep_in(home.join("palette-recent.json"));
    app.settings.keep_in(home.join("look"));
    app.coming_up.keep_in(home.join("calendar"));
    app.palette.home = Some(home);
}

/// ⇧⌘N, and New window of the palette: another window of the app, with its own connection to the
/// service, and nothing open in it.
pub fn new_window(app: &mut App, act: &mut Act) {
    let Some(opener) = app.proxy().cloned() else {
        return;
    };
    let mut sibling = app.sibling();
    if app.palette.home.is_some() {
        sibling.settings.poll_every(crate::settings::POLL);
        keep(&mut sibling);
    }
    let window = Window::new("Bate", SIZE, sibling, view as fn(&App, &Cx) -> El<App>);
    let id = window.id();
    window.runtime().update(|app, _| app.window = Some(id));
    prepare(&mut window.runtime());
    window.runtime().on_close_request(move |app: &mut App, _| {
        app.flush_draft();
        opener.send(let_go);
        true
    });
    act.open_window(&window);
    app.palette.windows.push(window);
}

/// Drops the windows that were closed: that ends their connections and their microphones. The
/// runtime that opened one holds it too, until it is asked to close it.
pub(crate) fn let_go(app: &mut App, act: &mut Act) {
    for window in app.palette.windows.extract_if(.., |w| !w.is_open()) {
        act.close_window(window.id());
    }
    if let Some(panel) = app.shell.quick.take_closed() {
        act.close_window(panel.id());
    }
}

/// The one font system of the runtimes made here. A picture with no window is drawn by one
/// renderer for the whole process, which keeps drawn glyphs under the numbers a font system gave
/// their faces: a second font system would number them otherwise and be handed glyphs of another
/// weight.
pub(crate) fn fonts() -> FontSystem {
    static FONTS: LazyLock<FontSystem> = LazyLock::new(FontSystem::new);
    FONTS.clone()
}

/// A runtime of the window over `app`, for a picture or a test.
pub fn runtime(app: App, size: (f32, f32), scale: f32, dark: bool) -> Runtime<App> {
    let view = view as fn(&App, &Cx) -> El<App>;
    let mut rt = Runtime::new_with_fonts(app, view, size, scale, dark, fonts());
    prepare(&mut rt);
    rt
}

/// Takes in what the service sends until `done` says the window has what it wanted, waiting for
/// the service as long as it takes, up to `SETTLE_LIMIT` of silence.
pub fn wait_until(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) -> Result<(), String> {
    wait_within(rt, SETTLE_LIMIT, done)
}

/// `wait_until`, with at most `limit` of silence by the clock on the wall, and four times that in
/// all: a window and a service that answer each other for ever are never silent.
pub fn wait_within(
    rt: &mut Runtime<App>,
    limit: Duration,
    done: impl Fn(&App) -> bool,
) -> Result<(), String> {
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
    let began = Instant::now();
    let mut heard = began;
    loop {
        rt.run_proxied();
        if done(rt.state()) {
            return Ok(());
        }
        // What the window itself waits for (typing that pauses, the next look at the devices) comes
        // by its clock, which only its host moves. It is no word of the service.
        let due = rt.timer_delay().map(Duration::from_secs_f32);
        let left = limit.saturating_sub(heard.elapsed());
        let (lock, wake) = &*gate;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (mut woken, _) = wake
            .wait_timeout_while(guard, due.map_or(left, |due| due.min(left)), |woken| {
                !*woken
            })
            .unwrap_or_else(|e| e.into_inner());
        let said = std::mem::take(&mut *woken);
        drop(woken);
        if said {
            heard = Instant::now();
            if heard - began > limit * 4 {
                return Err(format!(
                    "the window and the service went on talking, and what was waited for did not come; no answer yet to {:?}",
                    rt.state().state.unanswered()
                ));
            }
            continue;
        }
        match due {
            Some(due) if due < left => rt.advance(due.as_secs_f32().max(0.001)),
            _ => {
                return Err(format!(
                    "the service did not say what the window waited for; no answer yet to {:?}",
                    rt.state().state.unanswered()
                ));
            }
        }
    }
}

/// `wait_until`, for a test: it fails when the service does not say it.
pub fn settle(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
    if let Err(e) = wait_until(rt, done) {
        panic!("{e}");
    }
}

/// What a person waits for after a press: the rows are built and whatever opens, shuts or moves
/// has come to rest. As a script's `settle` line, for a test. A repeating motion does not count.
pub fn rest(rt: &mut Runtime<App>) {
    rt.finish_rows();
    for _ in 0..600 {
        if !rt.is_settling() {
            break;
        }
        rt.advance(1.0 / 60.0);
        rt.finish_rows();
    }
}

/// Settled as a picture is: the bots and projects are listed, the open conversation is in, the
/// service has answered everything it was asked and typing in the palette has paused.
pub fn picture_ready(app: &App) -> bool {
    // Quick Ask's panel has no conversation open until its question is sent.
    if app.panel.is_some() {
        return crate::quick_ask::ready(app);
    }
    (app.state.loaded || app.state.open.is_none())
        // A person who has just started has no bot and no project.
        && app.state.listed
        && app.state.idle()
        // Typed words that have not paused are not yet searched for.
        && !app.palette.waiting()
}

/// What the program was asked for, past the flags weft reads.
struct Asked {
    /// A made-up conversation of this many messages, to measure.
    messages: Option<usize>,
    /// The made-up service, though nothing else asks for it.
    fixture: bool,
    today: bool,
    /// Today, with this many things that did not reach a chat.
    undelivered: usize,
    /// Today, with these made-up calendars (`fixture::calendar`).
    calendar: Option<String>,
    /// A made-up world in which a bot asks for a secret.
    secret: bool,
    /// A made-up world in which the messages waiting behind Quill's turn are held.
    queue_paused: bool,
    /// A made-up world for a bot's Settings: what it reads and changes is answered.
    bot_settings: bool,
    /// A made-up world for a bot's Routines, Memory, Files, Channels and Mail.
    bot_pages: bool,
    /// A made-up world in which a bot wrote files that can be undone, and changes to look at.
    changes: bool,
    /// A made-up world for a project's Room, Bots, Settings and Surfaces.
    projects: bool,
    /// A made-up world for the machine side: a model can be reached, a shortcut, notifications.
    shell: bool,
    /// Three bots were asked for pictures.
    pictures: bool,
    /// Three bots answered with tables.
    tables: bool,
    /// A dictation that has already heard some words, to look at.
    voice: bool,
    /// A made-up recorder, for a meeting.
    meeting: bool,
    /// The same, with no way to reach a model: a chat says so.
    signed_out: bool,
    /// A person's first run: no bot, no project, and no way to reach a model.
    first_run: bool,
    /// The picture is Quick Ask's panel.
    quick: bool,
    /// The picture is the sign of dictation into any app: `listening`, `transcribing`, `writing`, `left` or
    /// `refused`.
    sign: Option<String>,
    rest: Vec<String>,
}

fn ask(args: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let mut asked = Asked {
        messages: None,
        fixture: false,
        today: false,
        undelivered: 0,
        calendar: None,
        secret: false,
        pictures: false,
        tables: false,
        queue_paused: false,
        bot_settings: false,
        bot_pages: false,
        changes: false,
        projects: false,
        shell: false,
        voice: false,
        meeting: false,
        signed_out: false,
        first_run: false,
        quick: false,
        sign: None,
        rest: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => asked.fixture = true,
            "--today" => asked.today = true,
            "--undelivered" => {
                let n = args.next().ok_or("--undelivered needs a number")?;
                asked.undelivered =
                    (n.parse()).map_err(|_| format!("--undelivered wants a number, got `{n}`"))?;
                asked.today = true;
            }
            "--calendar" => {
                asked.calendar = Some(args.next().ok_or("--calendar needs a name")?);
                asked.today = true;
            }
            "--secret" => asked.secret = true,
            "--pictures" => asked.pictures = true,
            "--tables" => asked.tables = true,
            "--queue-paused" => asked.queue_paused = true,
            "--bot-settings" => asked.bot_settings = true,
            "--bot-pages" => asked.bot_pages = true,
            "--changes" => asked.changes = true,
            "--projects" => asked.projects = true,
            "--shell" => asked.shell = true,
            "--voice" => asked.voice = true,
            "--meeting" => asked.meeting = true,
            "--signed-out" => asked.signed_out = true,
            "--first-run" => asked.first_run = true,
            "--quick" => asked.quick = true,
            "--sign" => asked.sign = Some(args.next().ok_or("--sign needs what it says")?),
            "--messages" => {
                let n = args.next().ok_or("--messages needs a number")?;
                asked.messages = Some(
                    n.parse()
                        .map_err(|_| format!("--messages wants a number, got `{n}`"))?,
                );
            }
            "--colours" => {
                let set = args.next().ok_or("--colours needs a name")?;
                if !crate::palettes::choose(&set) {
                    return Err(format!("--colours knows no `{set}`"));
                }
            }
            "--glass" => {
                let name = args.next().ok_or("--glass needs a name")?;
                if !crate::glass::choose(&name) {
                    return Err(format!("--glass knows no `{name}`"));
                }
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
/// - `--secret`: in the made-up world Bram asks for a secret too;
/// - `--queue-paused`: the messages waiting behind Quill's turn are held;
/// - `--bot-settings`: the made-up service answers what a bot's Settings reads and changes.
/// - `--voice`: a dictation has heard some words by the time the microphone is open.
/// - `--meeting`: a meeting can be recorded, by a recorder that hears nothing;
/// - `--changes`: in the made-up world Maple wrote files that can be undone.
/// - `--pictures`: Wren and Sedge made pictures, and Moss could not.
/// - `--tables`: Wren, Sedge and Moss answered with tables: two, a wide one and a long one.
/// - `--today`: the made-up service has a Brief, runs and spend for Today, and no bot is asked for,
///   so the window is on its first screen.
/// - `--undelivered N`: `--today` with N things that did not reach a chat.
/// - `--calendar off`: `--today` with made-up calendars: `off` (events, once they are shown),
///   `events`, `refused`, `none`, `no-account` or `asking`.
/// - `--projects`: a project's room, bots, settings and surfaces are answered, and change;
/// - `--colours zinc`: a set of colours of `palettes`, until one is read or chosen in Settings;
/// - `--glass sidebar`: how much of the window lets the desktop through (`glass`), likewise.
pub fn main(args: impl IntoIterator<Item = String>) -> Result<(), String> {
    let asked = ask(args)?;
    let args = Args::parse(asked.rest.clone())?;
    let size = args.size.unwrap_or(SIZE);
    let made_up = asked.fixture
        || asked.messages.is_some()
        || asked.secret
        || asked.queue_paused
        || asked.changes
        || args.script.is_some();
    let data = |asked: &Asked| {
        let mut data = if asked.secret {
            Data::with_secret()
        } else if asked.changes {
            Data::with_changes()
        } else {
            asked.messages.map_or_else(Data::sample, Data::long)
        };
        if asked.first_run {
            data = Data::nobody();
        }
        if asked.queue_paused {
            data.queue_paused.insert("b2".into(), true);
        }
        data
    };
    let start = |asked: &Asked| {
        let service = Fixture::start(data(asked));
        if asked.today {
            let mut today = crate::fixture::filled_today();
            today["undelivered"] = crate::fixture::undelivered(asked.undelivered);
            service.answer("list_today", today);
        }
        if asked.pictures {
            crate::made_pictures_made_up::install(&service);
        }
        if asked.tables {
            crate::tables_made_up::install(&service);
        }
        if asked.bot_settings {
            crate::bot_settings_made_up::install(&service);
            if asked.meeting {
                crate::bot_settings_made_up::recordings(&service);
            }
        }
        if asked.bot_pages {
            crate::botpages_made_up::install(&service);
        }
        if asked.projects {
            crate::projects_made_up::install(&service);
        }
        if asked.shell || asked.signed_out || asked.first_run || asked.quick {
            crate::shell_made_up::install(&service, !(asked.signed_out || asked.first_run));
            if asked.signed_out {
                // The chat then also shows the Keychain notice, so its picture is made.
                service.answer("get_keychain", serde_json::json!({"refused": true}));
            }
        }
        if asked.meeting {
            crate::shell_made_up::reply_to_prompts(&service, crate::shell_made_up::NOTES);
        }
        if asked.quick {
            crate::shell_made_up::reply_to_prompts(&service, crate::shell_made_up::REPLY);
        }
        service
    };
    if !args.headless() {
        // The made-up service ends after the window does.
        let service = asked.fixture.then(|| start(&asked));
        let (socket, want) = match &service {
            Some(service) => (service.socket().to_path_buf(), Some("b1")),
            None => (proto::paths::socket(), None),
        };
        let mut app = App::new(Bridge::start(socket), Zone::Local, None, want);
        app.settings.poll_every(crate::settings::POLL);
        #[cfg(target_os = "macos")]
        app.projects
            .pane
            .view_with(std::rc::Rc::new(crate::page_view::System));
        if asked.projects
            && let Some(service) = &service
        {
            (app.projects.pane).keep_home(crate::projects_made_up::home(service));
        }
        // What the person keeps outlasts the window; a made-up world keeps none.
        if service.is_none() {
            keep(&mut app);
            crate::shell::install_system(&mut app, proto::paths::home().join("window"));
        }
        // The machine side asks for what it needs in the window the person sits at.
        let watch = service.is_none() || asked.shell;
        let real = service.is_none();
        return weft::run_with("Bate", size, app, view, move |rt| {
            prepare(rt);
            if watch {
                rt.update(|app, _| crate::shell::start(app));
            }
            // The program's own service is started with the app, and what that says is shown.
            if real {
                // Before the loop runs, so that a call that started Bate finds it.
                #[cfg(target_os = "macos")]
                crate::services::install(rt.state());
                rt.update(|app, _| crate::shell::launch_service(app, None));
            }
        });
    }

    if let Some(says) = &asked.sign {
        return sign_picture(says, &args);
    }
    if !made_up {
        return real_picture(&args, size);
    }
    let service = start(&asked);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let want = (!asked.first_run && !asked.quick && !asked.today).then_some("b1");
    let mut app = App::new(bridge, Zone::Fixed(0), Some(app::picture_now()), want);
    // A script presses things: nothing is said aloud (a file panel or a link is only kept, for the
    // script to answer or to expect).
    app.set_voice(Box::new(Quiet));
    if asked.voice {
        let heard = crate::voice::MockVoiceBackend::default();
        heard.set_heard("check the failing unit");
        app.set_voice_backend(Arc::new(heard));
    }
    if asked.meeting {
        let home = service.socket().with_file_name("meeting");
        let recorder = crate::meeting::MadeUp::default();
        recorder.begins_with(&[
            crate::meeting::Event::Started,
            crate::meeting::Event::Time(754),
        ]);
        crate::meeting::install(&app, Some(Arc::new(recorder)), &home);
    }
    if let Some(name) = &asked.calendar {
        crate::fixture::calendar(&mut app.coming_up, name)?;
    }
    if asked.projects {
        app.projects
            .pane
            .keep_home(crate::projects_made_up::home(&service));
        app.projects
            .pane
            .view_with(std::rc::Rc::new(crate::projects_made_up::Viewer));
    }
    let mut rt = if asked.quick {
        crate::quick_ask::runtime(app, size, args.scale, args.dark)
    } else {
        runtime(app, size, args.scale, args.dark)
    };
    if asked.shell || asked.signed_out || asked.first_run {
        rt.update(|app, _| crate::shell::start(app));
    }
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
        // An error goes up to `main`, so that the made-up service is dropped and its folder removed.
        run_script(&mut rt, &source, &options)?;
    }
    output(&mut rt, &args)
}

/// The script of `args`, over the sign of dictation into any app.
fn sign_picture(says: &str, args: &Args) -> Result<(), String> {
    use crate::dictate::Sign;
    let sign = match says {
        "listening" => Sign::Listening("the late blue plums keep their shape in the pan".into()),
        "transcribing" => Sign::Transcribing,
        "writing" => Sign::Writing,
        "left" => Sign::Left {
            words: "The late blue plums keep their shape in the pan.".into(),
            why: "Notes is not in front any more: nothing was changed.".into(),
        },
        "refused" => Sign::Left {
            words: String::new(),
            why: "Bate does not dictate into a password field.".into(),
        },
        _ => return Err(format!("--sign knows no `{says}`")),
    };
    let path = args.script.as_ref().ok_or("--sign needs a --script")?;
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let snapshots = args
        .snapshots
        .clone()
        .unwrap_or_else(|| default_snapshots(path));
    let options = Options::from_env(path.display().to_string(), snapshots);
    let mut rt = crate::dictate::runtime(sign, args.scale, args.dark);
    script::run(&mut rt, &source, &options)
        .map(|_| ())
        .map_err(|e| e.to_string())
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
