//! `bate-helper`, wrapped as `Bate Helper.app` (`helper/bundle.sh`): the one program that holds
//! the macOS permissions Accessibility, Screen Recording and Full Disk Access, so the main app never needs them.
//! The service starts it and it connects to the service's helper socket; it does what a
//! `Call` says and quits when the service goes. The protocol is in `PROTOCOL.md`.

mod area;
mod ax;
mod messages;

use proto::desktop::{Call, Denylist, Frame, MAX_FRAME, Request};
use proto::{read_frame, write_frame};
use std::ffi::OsStr;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, exit};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const NO_ACCESSIBILITY: &str = "Bate Helper is not allowed to control apps. The user must allow it in System Settings > Privacy & Security > Accessibility.";
const NO_SCREEN: &str = "Bate Helper is not allowed to record the screen. The user must allow it in System Settings > Privacy & Security > Screen Recording.";

fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some_and(|a| a == area::FLAG) {
        area::run();
    }
    // The service passes its socket when it starts the helper.
    let socket =
        socket_path_from_args(std::env::args_os()).unwrap_or_else(proto::paths::helper_socket);
    let home = home_for_socket(&socket);
    let stream = match connect(&socket) {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("bate-helper: cannot use {}: {e}", socket.display());
            return ExitCode::FAILURE;
        }
    };
    let out = match stream.try_clone() {
        Ok(cloned) => Arc::new(Mutex::new(cloned)),
        Err(e) => {
            eprintln!("bate-helper: {e}");
            return ExitCode::FAILURE;
        }
    };
    let status = || {
        (
            ax::trusted(),
            ax::can_capture(),
            messages::full_disk_access(),
        )
    };
    let mut last = status();
    // Started for Quick Ask (`--ask-when-used`): each permission is asked for when a call first
    // needs it, not all at once. Started for a bot, or from Settings: all at once, as before.
    if !std::env::args_os().any(|a| a == "--ask-when-used") {
        ax::ask_accessibility();
        ax::ask_screen_recording();
    }
    send(&out, &frame(last));
    // The user grants a permission in System Settings while the helper runs.
    let watcher = out.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(2));
            let now = status();
            if now != last {
                last = now;
                send(&watcher, &frame(now));
            }
        }
    });

    let mut input = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut seen = ax::Readings::start();
    // The box for a part of the screen, while the person is asked to draw it.
    let mut drawing: Option<area::Drawing> = None;
    loop {
        let request = match read_frame::<Request>(&mut input, MAX_FRAME, &mut buf) {
            Ok(Some(request)) => request,
            Ok(None) => return ExitCode::SUCCESS,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => continue,
            Err(_) => return ExitCode::SUCCESS,
        };
        if matches!(request.call, Call::Area | Call::AreaStop) {
            if let Some(before) = drawing.take() {
                area::stop(&before);
            }
            if matches!(request.call, Call::Area) {
                drawing = ask_for_area(request.id, &out, &home);
            }
            continue;
        }
        let looked = matches!(request.call, Call::Look { .. });
        let kept = matches!(request.call, Call::Selection | Call::Field { .. });
        let reply = match run(request.call, request.reading, &mut seen, &home) {
            Ok((output, png)) => Frame::Reply {
                id: request.id,
                output: Some(output),
                png: png.map(|png| base64(&png)),
                error: None,
                reading: if kept {
                    seen.latest_field()
                } else {
                    looked.then(|| seen.latest())
                },
            },
            Err(error) => failed(request.id, error),
        };
        send(&out, &reply);
    }
}

fn failed(id: u64, error: String) -> Frame {
    Frame::Reply {
        id,
        output: None,
        png: None,
        error: Some(error),
        reading: None,
    }
}

/// Asks the person for a part of the screen, and answers the request `id` from a thread of its own
/// once they have drawn it or gone back: other calls are answered meanwhile. The box comes back
/// when it is there to be stopped.
fn ask_for_area(id: u64, out: &Arc<Mutex<UnixStream>>, home: &Path) -> Option<area::Drawing> {
    let asked = if ax::can_capture() {
        area::ask()
    } else {
        ax::ask_screen_recording();
        Err(NO_SCREEN.into())
    };
    let (drawing, printed) = match asked {
        Ok(asked) => asked,
        Err(why) => {
            send(out, &failed(id, why));
            return None;
        }
    };
    let (out, home, waits) = (out.clone(), home.to_owned(), drawing.clone());
    thread::spawn(move || {
        let png = area::drawn(&waits, printed)
            .map(|area| ax::area(&area, &Denylist::load_local(&home)))
            .transpose();
        let reply = match png {
            Ok(png) => Frame::Reply {
                id,
                output: Some(String::new()),
                png: png.map(|png| base64(&png)),
                error: None,
                reading: None,
            },
            Err(why) => failed(id, why),
        };
        send(&out, &reply);
    });
    Some(drawing)
}

/// Returns the first non-flag argument after `argv[0]` (ignoring `--ask-when-used`).
fn socket_path_from_args<I, S>(args: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .skip(1)
        .find(|arg| arg.as_ref() != OsStr::new("--ask-when-used"))
        .map(|arg| PathBuf::from(arg.as_ref()))
}

/// Connects to the service. The helper holds the user's privacy permissions, so it does what a
/// socket says only when the program on the other end is the service's own `appd`, and, when
/// the helper is signed with a certificate, signed with the same one: a program of the user's
/// that runs the helper against a socket of its own gets nothing.
// shortcut: an unsigned or ad-hoc helper (a dev run) checks the program's name only.
fn connect(socket: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket)?;
    match proto::desktop::peer_exe(&stream) {
        Some(exe)
            if proto::desktop::is_service(&exe) && proto::signer::peer_is_same_signer(&stream) =>
        {
            Ok(stream)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the other end is not Bate's service",
        )),
    }
}

fn frame((accessibility, screen_recording, full_disk_access): (bool, bool, bool)) -> Frame {
    Frame::Status {
        accessibility,
        screen_recording,
        full_disk_access,
        area: true,
    }
}

/// Writes `frame` to `out`. If a `Reply` exceeds `limit`, sends a compact error reply for the
/// same request id instead so the caller gets an error and the helper stays alive.
fn write_or_fallback(out: &mut impl io::Write, frame: &Frame, limit: usize) -> io::Result<()> {
    match write_frame(out, frame, limit) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            if let Frame::Reply { id, .. } = frame {
                let fallback = Frame::Reply {
                    id: *id,
                    output: None,
                    png: None,
                    error: Some("response exceeded maximum frame size".into()),
                    reading: None,
                };
                write_frame(out, &fallback, limit)
            } else {
                Ok(())
            }
        }
        Err(e) => Err(e),
    }
}

/// A closed socket means the service is gone: so is the helper's reason to run.
fn send(out: &Mutex<UnixStream>, frame: &Frame) {
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    if write_or_fallback(&mut *out, frame, MAX_FRAME).is_err() {
        // Called from the permission-watcher thread as well as main; exit the process at once.
        #[allow(clippy::disallowed_methods)]
        exit(0);
    }
}

/// Derives the local service home from `<home>/run/helper.sock`, falling back to `proto::paths::home()`.
fn home_for_socket(socket: &Path) -> PathBuf {
    socket
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "run"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(proto::paths::home)
}

/// Does one call: the text for the bot, and for a screenshot the PNG.
fn run(
    call: Call,
    reading: Option<u64>,
    seen: &mut ax::Readings,
    home: &Path,
) -> Result<(String, Option<Vec<u8>>), String> {
    let denylist = Denylist::load_local(home);
    let call = match call {
        Call::Messages { query, with, limit } => {
            return messages::read(
                &messages::chat_db(),
                query.as_deref(),
                with.as_deref(),
                limit,
            )
            .map(|text| (text, None));
        }
        Call::ActiveContext => {
            let ctx = ax::active_context(&denylist)?;
            return Ok((ctx.to_bounded_json(), None));
        }
        // Quick Ask's own calls (`Call::parse` never lets a bot ask for them).
        Call::Windows => {
            return Ok((ax::windows_list(&ax::windows(&denylist), &denylist), None));
        }
        Call::Selection => {
            if !ax::trusted() {
                ax::ask_accessibility();
                return Err(NO_ACCESSIBILITY.into());
            }
            seen.keep_field(None);
            let (text, field) = ax::selection(&ax::raw_windows(), &denylist)?;
            seen.keep_field(field);
            return Ok((text, None));
        }
        Call::Field { pid, until } => {
            if !ax::trusted() {
                ax::ask_accessibility();
                return Err(NO_ACCESSIBILITY.into());
            }
            seen.keep_field(None);
            seen.keep_field(ax::field(pid, until, &ax::raw_windows(), &denylist)?);
            return Ok((String::new(), None));
        }
        Call::PutIn { text, until } => {
            if !ax::trusted() {
                ax::ask_accessibility();
                return Err(NO_ACCESSIBILITY.into());
            }
            let field = seen.field(reading)?;
            ax::put_in(field, &text, until, &ax::raw_windows(), &denylist)?;
            return Ok(("Done.".into(), None));
        }
        Call::Screen { window } => {
            if !ax::can_capture() {
                ax::ask_screen_recording();
                return Err(NO_SCREEN.into());
            }
            let png = match window {
                None => ax::screen(&denylist)?,
                Some(id) => {
                    let raw = ax::raw_windows();
                    let win = raw
                        .iter()
                        .find(|w| w.id == id)
                        .ok_or(format!("Window {id} is not on screen any more."))?;
                    ax::screenshot(win, &denylist)?
                }
            };
            return Ok(("A picture.".into(), Some(png)));
        }
        call => call,
    };
    let raw_wins = ax::raw_windows();
    let needs_accessibility = !matches!(call, Call::Apps | Call::Screenshot { .. });
    // Asked here too: a helper started for Quick Ask has not asked for everything at its start.
    if needs_accessibility && !ax::trusted() {
        ax::ask_accessibility();
        return Err(NO_ACCESSIBILITY.into());
    }
    match call {
        Call::Messages { .. }
        | Call::ActiveContext
        | Call::Windows
        | Call::Selection
        | Call::Field { .. }
        | Call::PutIn { .. }
        | Call::Screen { .. }
        | Call::Area
        | Call::AreaStop => {
            unreachable!("answered above")
        }
        Call::Apps => Ok((ax::apps_text(&raw_wins, &denylist), None)),
        Call::Look { app, window } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let (text, tree) = ax::look(win, &denylist)?;
            seen.keep(tree);
            Ok((text, None))
        }
        Call::Screenshot { app, window } => {
            if !ax::can_capture() {
                ax::ask_screen_recording();
                return Err(NO_SCREEN.into());
            }
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let png = ax::screenshot(win, &denylist)?;
            Ok((
                format!("A picture of window {} of {}.", win.id, win.owner),
                Some(png),
            ))
        }
        Call::Press {
            app,
            window,
            element,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let tree = seen.tree(reading, win)?;
            ax::press(tree, element, &denylist).map(|text| (text, None))
        }
        Call::SetValue {
            app,
            window,
            element,
            value,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let tree = seen.tree(reading, win)?;
            ax::set_value(tree, element, &value, &denylist).map(|text| (text, None))
        }
        Call::Type {
            app,
            window,
            text,
            element,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let focus = match element {
                Some(n) => Some((seen.tree(reading, win)?, n)),
                None => None,
            };
            ax::type_text(win, focus, &text, &denylist).map(|text| (text, None))
        }
        Call::KeyChord {
            app,
            window,
            key,
            modifiers,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            ax::key_chord(win, &key, &modifiers, &denylist).map(|text| (text, None))
        }
        Call::Menu { app, path } => {
            let win = ax::find_target(&raw_wins, &app, None, &denylist)?;
            ax::menu(win, &path, &denylist).map(|text| (text, None))
        }
        Call::Scroll {
            app,
            window,
            element,
            dx,
            dy,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            let focus = match element {
                Some(n) => Some((seen.tree(reading, win)?, n)),
                None => None,
            };
            ax::scroll(win, focus, dx, dy, &denylist).map(|text| (text, None))
        }
        Call::Click {
            app,
            window,
            x,
            y,
            double,
        } => {
            let win = ax::find_target(&raw_wins, &app, window, &denylist)?;
            ax::click(win, x, y, double, &denylist).map(|text| (text, None))
        }
    }
}

/// Standard base64, padded.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn the_helper_connects_only_to_the_service_program() {
        let socket = std::env::temp_dir().join(format!("helper-peer-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        // This test program is not `appd`: a socket of its own gets no helper.
        let _listener = UnixListener::bind(&socket).unwrap();
        let refused = connect(&socket).expect_err("a stranger was trusted");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn socket_path_ignores_ask_when_used_flag() {
        assert_eq!(socket_path_from_args(["bate-helper"]), None);
        assert_eq!(
            socket_path_from_args(["bate-helper", "--ask-when-used"]),
            None
        );
        assert_eq!(
            socket_path_from_args(["bate-helper", "--ask-when-used", "/tmp/helper.sock"]),
            Some(PathBuf::from("/tmp/helper.sock"))
        );
        assert_eq!(
            socket_path_from_args(["bate-helper", "/tmp/helper.sock", "--ask-when-used"]),
            Some(PathBuf::from("/tmp/helper.sock"))
        );
    }

    #[test]
    fn oversized_reply_writes_error_fallback_instead_of_failing() {
        let oversized = Frame::Reply {
            id: 42,
            output: Some("A picture.".into()),
            png: Some("A".repeat(1024)),
            error: None,
            reading: None,
        };
        let mut wire = Vec::new();
        write_or_fallback(&mut wire, &oversized, 256).unwrap();

        let mut reader = io::Cursor::new(wire);
        let mut buf = Vec::new();
        let got = read_frame::<Frame>(&mut reader, 256, &mut buf).unwrap();
        assert_eq!(
            got,
            Some(Frame::Reply {
                id: 42,
                output: None,
                png: None,
                error: Some("response exceeded maximum frame size".into()),
                reading: None,
            })
        );
    }

    #[test]
    fn broken_pipe_is_propagated_from_write_or_fallback() {
        struct BrokenWriter;
        impl io::Write for BrokenWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let err = write_or_fallback(&mut BrokenWriter, &frame((true, true, true)), MAX_FRAME)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }
}
