//! The window: a small shell around the macOS system web view. The page is the interface;
//! the shell gives each window two calls (send a line to the service, receive the next line)
//! and a few more (open another window, start dictation, a folder or file panel, the Dock badge, a notification),
//! keeps it on its own local files, and adds the menus and the menu-bar icon.

mod files;
mod notify;
mod quick;
mod service;

use native::bridge::Bridge;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSModalResponseOK, NSOpenPanel};
use service::Note;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::utils::config::WindowEffectsConfig;
use tauri::utils::{WindowEffect, WindowEffectState};
use tauri::webview::{NewWindowFeatures, NewWindowResponse};
use tauri::{
    AppHandle, Manager, RunEvent, State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

/// Each window's own connection to the service: its page reads every line it is sent.
#[derive(Default)]
struct Bridges(Mutex<HashMap<String, Arc<Bridge>>>);

impl Bridges {
    fn of(&self, window: &str) -> Arc<Bridge> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let bridge = all
            .entry(window.to_owned())
            .or_insert_with(|| Arc::new(Bridge::start(proto::paths::socket())));
        bridge.clone()
    }

    fn close(&self, window: &str) {
        let gone = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(window);
        if let Some(bridge) = gone {
            bridge.stop();
        }
    }
}

#[tauri::command]
fn send(bridges: State<'_, Bridges>, window: WebviewWindow, line: String) -> Result<(), String> {
    bridges.of(window.label()).send(&line)
}

#[tauri::command]
async fn recv(bridges: State<'_, Bridges>, window: WebviewWindow) -> Result<String, String> {
    let bridge = bridges.of(window.label());
    tauri::async_runtime::spawn_blocking(move || bridge.recv())
        .await
        .map_err(|e| e.to_string())?
}

/// What the page shows while the service is not there: macOS wants an approval, or the
/// service could not be started. `None`: nothing to tell.
#[tauri::command]
fn service_note(note: State<'_, Note>) -> Option<String> {
    note.get()
}

/// The version built into this window shell, so the page can notice if the service is on another.
#[tauri::command]
fn window_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Returns the per-bot session nonce for `botfile://` frames, generating one on first request.
#[tauri::command]
fn botfile_nonce(nonces: State<'_, files::NonceStore>, bot: String) -> Result<String, String> {
    nonces.nonce_for(&bot)
}

#[tauri::command]
fn new_window(app: AppHandle) -> Result<(), String> {
    open_window(&app).map_err(|e| e.to_string())
}

/// The Dock icon's badge: how many bots wait for the person; 0 takes it off. Every window
/// says the same count, as every window sees the same service.
#[tauri::command]
fn set_badge(window: WebviewWindow, count: u32) -> Result<(), String> {
    window
        .set_badge_count((count > 0).then_some(i64::from(count)))
        .map_err(|e| e.to_string())
}

/// A notification that `bot` waits for the person's answer to `id`, a question of `conversation`;
/// a click on it opens that bot in a window, and with `actions` it has the buttons that answer.
/// See `notify`.
#[tauri::command]
fn notify_waiting(
    bot: String,
    conversation: String,
    id: String,
    title: String,
    body: String,
    actions: bool,
) -> Result<(), String> {
    notify::waiting(&bot, &conversation, &id, &title, &body, actions)
}

/// Starts the system's Dictation in the box that has focus, as the Edit menu's Start
/// Dictation… does (macOS adds that item to the Edit menu itself). The system does the
/// listening, and asks the user itself the first time.
// shortcut: Dictation runs on-device only where macOS offers that (Apple silicon, supported
// languages); elsewhere macOS may send audio to Apple. Upgrade if that must be refused.
#[tauri::command]
fn start_dictation() -> Result<(), String> {
    // Commands that are not `async` run on the main thread, where AppKit may be used.
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    // SAFETY: `startDictation:` is a selector without arguments, sent down the responder chain.
    let sent = unsafe {
        NSApplication::sharedApplication(main).sendAction_to_from(sel!(startDictation:), None, None)
    };
    if sent {
        Ok(())
    } else {
        Err("Dictation is not available here: turn it on in System Settings, Keyboard".into())
    }
}

/// The system's own open panel for a folder (`folder`) or a file: the path chosen, or `None`
/// when the person cancels. The page asks; nothing is read from the path here.
#[tauri::command]
fn pick_path(folder: bool) -> Result<Option<String>, String> {
    // Commands that are not `async` run on the main thread, where AppKit may be used.
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let panel = NSOpenPanel::openPanel(main);
    panel.setCanChooseDirectories(folder);
    panel.setCanChooseFiles(!folder);
    panel.setAllowsMultipleSelection(false);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    Ok(panel
        .URL()
        .and_then(|url| url.path())
        .map(|p| p.to_string()))
}

/// Hides Quick Ask's panel and shows `bot` in a window, the bot's newest conversation (the question
/// just asked) in front. The page asks after "Open in Bate".
#[tauri::command]
fn open_in_bate(app: AppHandle, bot: String) -> Result<(), String> {
    if !notify::is_bot_id(&bot) {
        return Err("not a bot".into());
    }
    quick::hide(&app);
    open_bot(&app, &bot);
    Ok(())
}

/// Makes `shortcut` (`Ctrl+Alt+Space`) the one that opens Quick Ask's panel, or none. Refused with
/// the system's reason when another app holds the key. Sync commands run on the main thread.
#[tauri::command]
fn set_quick_shortcut(app: AppHandle, shortcut: Option<String>) -> Result<(), String> {
    quick::set_shortcut(&app, shortcut.as_deref())
}

/// Closes Quick Ask's panel (Esc).
#[tauri::command]
fn hide_quick(app: AppHandle) {
    quick::hide(&app);
}

/// The windows of the app: Quick Ask's panel is not one.
fn windows(app: &AppHandle) -> Vec<WebviewWindow> {
    let mut all = app.webview_windows();
    all.remove(quick::LABEL);
    all.into_values().collect()
}

/// Opens one more window on the page.
fn open_window(app: &AppHandle) -> tauri::Result<()> {
    open_window_on(app, None)
}

/// A window comes forward and shows `bot` (a bot id: nothing else goes into the script); with none
/// open, one opens on it.
fn open_bot(app: &AppHandle, bot: &str) {
    if !notify::is_bot_id(bot) {
        return;
    }
    let Some(window) = windows(app).into_iter().next() else {
        let _ = open_window_on(app, Some(bot));
        return;
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    let _ = window.eval(format!(
        "dispatchEvent(new CustomEvent('bate-open-bot', {{ detail: '{bot}' }}))"
    ));
}

/// A view of its own is opened by the shell alone: a link goes to the user's browser.
fn deny_new_window(url: Url, _: NewWindowFeatures) -> NewWindowResponse<tauri::Wry> {
    open_outside(&url);
    NewWindowResponse::Deny
}

/// `bot`: the bot the window opens on (a bot id).
fn open_window_on(app: &AppHandle, bot: Option<&str>) -> tauri::Result<()> {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let label = format!("bate-{}", OPENED.fetch_add(1, Ordering::Relaxed));
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Bate")
        // The page runs under the title bar; its sidebar and header move the window (`data-tauri-drag-region`).
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .inner_size(1000.0, 700.0)
        // The ground lets the desktop through, blurred (#313); the page keeps its sheets solid.
        .transparent(true)
        .effects(WindowEffectsConfig {
            effects: vec![WindowEffect::Sidebar],
            // Always on: following the window's focus turns the ground opaque whenever another app is in front.
            state: Some(WindowEffectState::Active),
            ..Default::default()
        })
        // Files dropped on the page reach the page (attachments), not the shell.
        .disable_drag_drop_handler()
        .on_navigation(stays)
        .on_new_window(deny_new_window);
    if let Some(bot) = bot.filter(|b| notify::is_bot_id(b)) {
        builder = builder.initialization_script(format!("window.__BATE_OPEN__ = '{bot}';"));
    }
    let window = builder.build()?;
    window.set_focus()
}

/// What the menus do that the page does: the page is told the item's id.
const PAGE_ITEMS: [&str; 4] = ["new-bot", "find", "palette", "settings"];

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, text: &str, keys: &str| {
        MenuItemBuilder::with_id(id, text)
            .accelerator(keys)
            .build(app)
    };
    let bate = SubmenuBuilder::new(app, "Bate")
        .about(None)
        .separator()
        .item(&item("settings", "Settings…", "CmdOrCtrl+,")?)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&item("quit", "Quit Bate", "CmdOrCtrl+Q")?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("new-bot", "New Bot", "CmdOrCtrl+N")?)
        .item(&item("new-window", "New Window", "CmdOrCtrl+Shift+N")?)
        .separator()
        .close_window()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&item("find", "Find…", "CmdOrCtrl+F")?)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&item("palette", "Command Palette…", "CmdOrCtrl+K")?)
        .separator()
        .fullscreen()
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .build()?;
    MenuBuilder::new(app)
        .items(&[&bate, &file, &edit, &view, &window])
        .build()
}

/// A menu or menu-bar item was chosen.
fn chosen(app: &AppHandle, id: &str) {
    match id {
        "quit" => app.exit(0),
        "new-window" => {
            let _ = open_window(app);
        }
        "open" => match windows(app).into_iter().next() {
            Some(window) => {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
            None => {
                let _ = open_window(app);
            }
        },
        id if PAGE_ITEMS.contains(&id) => {
            let windows = app.webview_windows();
            let focused = windows.values().find(|w| w.is_focused().unwrap_or(false));
            if let Some(window) = focused {
                // `id` is one of `PAGE_ITEMS`: nothing from outside goes into the script.
                let _ = window.eval(format!(
                    "dispatchEvent(new CustomEvent('bate-menu', {{ detail: '{id}' }}))"
                ));
            }
        }
        _ => {}
    }
}

/// Whether a view (the page or one of its frames) may go to `url`: only to the page's own
/// files and to bots' files. The page's `frame-src botfile:` already stops a frame going
/// elsewhere; this is the second lock, as it also runs for frames.
fn stays(url: &Url) -> bool {
    matches!(
        (url.scheme(), url.host_str()),
        ("tauri" | "botfile", Some("localhost"))
    )
}

const DEFAULT_OPENER: &str = "/usr/bin/open";

fn opener_with(env_val: Option<std::ffi::OsString>, is_debug: bool) -> std::ffi::OsString {
    env_val
        .filter(|v| is_debug && !v.is_empty())
        .unwrap_or_else(|| DEFAULT_OPENER.into())
}

fn opener() -> std::ffi::OsString {
    #[cfg(debug_assertions)]
    {
        opener_with(std::env::var_os("BATE_OPENER"), true)
    }
    #[cfg(not(debug_assertions))]
    {
        opener_with(None, false)
    }
}

/// The page opens a link in a new window (`target="_blank"`, `window.open`); it goes to the
/// user's browser. A bot's frame can't: its sandbox has no `allow-popups`.
fn open_outside(url: &Url) {
    let web = matches!(url.scheme(), "http" | "https") && url.host_str().is_some();
    if web || url.scheme() == "mailto" {
        // `BATE_OPENER` (debug builds only): `window/check-frames.sh` records what would open instead.
        let _ = std::process::Command::new(opener())
            .arg(url.as_str())
            .spawn();
    }
}

/// Serves `botfile://` requests fail-closed: every request must carry the matching per-bot
/// session nonce in `?nonce=`, otherwise it is refused with `403 Forbidden`.
fn serve_botfile(
    home: &std::path::Path,
    url: &str,
    nonces: &files::NonceStore,
) -> tauri::http::Response<Vec<u8>> {
    files::serve_scoped(home, url, nonces, &[])
}

fn main() {
    // `tauri::generate_context!()` expands to `std::process::exit` on internal asset errors.
    #[allow(clippy::disallowed_methods)]
    let context = tauri::generate_context!();
    let app = tauri::Builder::default()
        .manage(Bridges::default())
        .manage(Note::default())
        .manage(files::NonceStore::default())
        .invoke_handler(tauri::generate_handler![
            send,
            recv,
            new_window,
            start_dictation,
            service_note,
            window_version,
            botfile_nonce,
            set_badge,
            notify_waiting,
            pick_path,
            set_quick_shortcut,
            hide_quick,
            open_in_bate
        ])
        .register_uri_scheme_protocol("botfile", |ctx, request| {
            let url = request.uri().to_string();
            let nonces = ctx.app_handle().state::<files::NonceStore>();
            serve_botfile(&proto::paths::home(), &url, &nonces)
        })
        .menu(menu)
        .on_menu_event(|app, event| chosen(app, event.id().as_ref()))
        .on_window_event(|window, event| match event {
            WindowEvent::Destroyed => window.state::<Bridges>().close(window.label()),
            // Clicking away from the panel, onto another app, puts it away.
            WindowEvent::Focused(false) if window.label() == quick::LABEL => {
                quick::hide(window.app_handle());
            }
            _ => {}
        })
        .setup(|app| {
            let handle = app.handle();
            let tray = MenuBuilder::new(handle)
                .text("open", "Open Bate")
                .text("new-window", "New Window")
                .separator()
                .text("quit", "Quit Bate")
                .build()?;
            let mut icon = TrayIconBuilder::with_id("bate").menu(&tray).tooltip("Bate");
            if let Some(image) = app.default_window_icon() {
                icon = icon.icon(image.clone());
            }
            icon.build(app)?;
            app.state::<Note>().start();
            notify::listen(handle);
            quick::restore(handle);
            open_window(handle)?;
            Ok(())
        })
        .build(context)
        .expect("the window could not start");
    app.run(|app, event| match event {
        // The last window closed: Bate stays in the menu bar. Quit ends it.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // Clicked in the Dock with no window open.
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => {
            let _ = open_window(app);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_may_hold_only_bots_files() {
        // The first lock on a bot's page: a frame navigating itself anywhere else is refused by
        // the web view (measured: with `https:` added here, its self-navigation got out).
        let conf = include_str!("../tauri.conf.json");
        let frames: Vec<&str> = conf
            .split(';')
            .filter_map(|d| d.trim().strip_prefix("frame-src "))
            .map(|d| d.split('"').next().unwrap_or(d))
            .collect();
        assert_eq!(frames, ["botfile:"]);
    }

    #[test]
    fn the_page_may_call_every_command_the_shell_has() {
        // A command without its permission fails only when the page calls it.
        let build = include_str!("../build.rs");
        let listed = build
            .split("commands(&[")
            .nth(1)
            .and_then(|c| c.split(']').next());
        let capability = include_str!("../capabilities/default.json");
        for command in listed
            .unwrap()
            .split(',')
            .map(|c| c.trim().trim_matches('"'))
            .filter(|c| !c.is_empty())
        {
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(capability.contains(&permission), "{permission}");
        }
    }

    #[test]
    fn a_view_stays_on_the_pages_files_and_bots_files() {
        let stays = |url: &str| stays(&Url::parse(url).unwrap());
        assert!(stays("tauri://localhost/index.html"));
        assert!(stays("botfile://localhost/b1/chart.html"));
        for refused in [
            "https://example.com/?leak",
            "http://example.com/",
            "mailto:ada@example.com",
            "tauri://elsewhere/x",
            "botfile://elsewhere/b1/x",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "data:text/html,x",
            "about:blank",
        ] {
            assert!(!stays(refused), "{refused}");
        }
    }

    #[test]
    fn botfile_protocol_fails_closed_without_matching_nonce() {
        let home = std::env::temp_dir().join(format!("bate-main-botfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let b1 = home.join("bots").join("b1");
        let b2 = home.join("bots").join("b2");
        std::fs::create_dir_all(&b1).unwrap();
        std::fs::create_dir_all(&b2).unwrap();
        std::fs::write(b1.join("chart.html"), "<p>b1</p>").unwrap();
        std::fs::write(b2.join("secret.txt"), "b2-secret").unwrap();

        let nonces = files::NonceStore::default();
        let n1 = nonces.nonce_for("b1").unwrap();

        // Missing ?nonce= is always 403 Forbidden (both for a bot with a nonce and another bot).
        for missing in [
            "botfile://localhost/b1/chart.html",
            "botfile://localhost/b2/secret.txt",
        ] {
            let res = serve_botfile(&home, missing, &nonces);
            assert_eq!(
                res.status(),
                tauri::http::StatusCode::FORBIDDEN,
                "{missing}"
            );
            assert!(res.body().is_empty(), "{missing}");
            assert_eq!(
                res.headers()[tauri::http::header::CONTENT_SECURITY_POLICY],
                files::POLICY,
                "{missing}"
            );
        }

        // Cross-bot nonce is 403 Forbidden.
        let cross = serve_botfile(
            &home,
            &format!("botfile://localhost/b2/secret.txt?nonce={n1}"),
            &nonces,
        );
        assert_eq!(cross.status(), tauri::http::StatusCode::FORBIDDEN);
        assert!(cross.body().is_empty());

        // Matching nonce succeeds with per-bot CSP (not scheme-wide `botfile:`).
        let ok = serve_botfile(
            &home,
            &format!("botfile://localhost/b1/chart.html?nonce={n1}"),
            &nonces,
        );
        assert_eq!(ok.status(), tauri::http::StatusCode::OK);
        assert_eq!(ok.body(), b"<p>b1</p>");
        let csp = ok.headers()[tauri::http::header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("botfile://localhost/b1/"), "{csp}");
        assert!(
            !csp.contains("botfile: ") && !csp.contains("botfile:;"),
            "{csp}"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn opener_honors_override_only_in_debug_builds() {
        use std::ffi::OsString;

        assert_eq!(
            opener_with(Some(OsString::from("/tmp/fake-open")), true),
            OsString::from("/tmp/fake-open")
        );
        assert_eq!(
            opener_with(Some(OsString::from("")), true),
            OsString::from(DEFAULT_OPENER)
        );
        assert_eq!(opener_with(None, true), OsString::from(DEFAULT_OPENER));
        assert_eq!(
            opener_with(Some(OsString::from("/tmp/fake-open")), false),
            OsString::from(DEFAULT_OPENER)
        );
        assert_eq!(opener_with(None, false), OsString::from(DEFAULT_OPENER));
    }
}
