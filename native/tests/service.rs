//! `Bridge` and `State` together, against a made-up service on a Unix socket.

use native::bridge::Bridge;
use native::state::{Connection, State};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// How long a test waits for the service before it calls it a failure.
const PATIENCE: Duration = Duration::from_secs(30);

/// A folder for the socket; it is removed when the test is over.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Says `hello`, then answers each request it is sent as a service would, until the window closes.
fn serve(listener: UnixListener) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .write_all(b"{\"type\":\"hello\",\"app\":\"appd\",\"protocols\":[1],\"pid\":1}\n")
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let request: Value = serde_json::from_str(&line).unwrap();
        line.clear();
        let data = match request["type"].as_str().unwrap() {
            "hello" => json!({"protocol": 1}),
            "list_bots" => json!({"bots": [
                {"id": "b1", "name": "Ann", "busy": false},
                {"id": "b2", "name": "Bo", "waiting": true},
            ]}),
            "list_projects" => json!({"projects": [{"id": "p1", "name": "Work", "bots": ["b1"]}]}),
            _ => continue,
        };
        // An event first: it is no reply, and the window must go on.
        stream
            .write_all(b"{\"type\":\"surfaces_changed\",\"projectId\":\"p1\"}\n")
            .unwrap();
        let reply = json!({"id": request["id"], "type": "response", "command": request["type"], "success": true, "data": data});
        stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
    }
}

#[test]
fn the_bridge_and_the_state_list_the_bots_the_service_answers_with() {
    let folder = Folder(std::env::temp_dir().join(format!("native-{}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let socket = folder.0.join("s.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let service = thread::spawn(move || serve(listener));

    let bridge = Bridge::start(socket);
    let mut state = State::new();
    // Each line of the service goes through the state; what it asks for goes back.
    while state.bots.is_empty() || state.projects.is_empty() {
        let line = bridge.recv().unwrap();
        for request in state.line(&line) {
            bridge.send(&request).unwrap();
        }
    }
    assert_eq!(state.connection, Connection::Connected);
    let names: Vec<_> = state.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Ann", "Bo"]);
    assert!(state.bots[1].waiting);
    assert_eq!(state.projects[0].name, "Work");
    assert_eq!(state.error, None);

    bridge.stop();
    service.join().unwrap();
}

#[test]
fn the_bridge_wakes_its_taker_for_a_line_that_finds_the_inbox_empty() {
    let folder = Folder(std::env::temp_dir().join(format!("native-wake-{}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let socket = folder.0.join("s.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let service = thread::spawn(move || serve(listener));

    let bridge = Bridge::start(socket);
    let (wake, woken) = mpsc::channel();
    bridge.on_lines(move || {
        let _ = wake.send(());
    });
    // The service's `hello` is the one line there is: it woke the taker, and is taken, once.
    woken
        .recv_timeout(PATIENCE)
        .expect("the first line woke the taker");
    let hello: Value = serde_json::from_str(&bridge.try_recv().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(bridge.try_recv(), None);

    // The inbox is empty again, so the next line wakes the taker again.
    bridge
        .send(r#"{"id":1,"type":"hello","protocol":1}"#)
        .unwrap();
    bridge.send(r#"{"id":2,"type":"list_bots"}"#).unwrap();
    woken
        .recv_timeout(PATIENCE)
        .expect("the next line woke it again");
    let next: Value = serde_json::from_str(&bridge.recv().unwrap()).unwrap();
    assert_eq!(next["type"], "surfaces_changed");

    bridge.stop();
    service.join().unwrap();
}

#[test]
fn the_program_opens_and_draws_its_window() {
    let folder = Folder(std::env::temp_dir().join(format!("native-draws-{}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let picture = folder.0.join("window.png");
    let out = Command::new(env!("CARGO_BIN_EXE_native"))
        .arg("--fixture")
        .arg("--snap")
        .arg(&picture)
        .output()
        .expect("the program starts");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(std::fs::metadata(&picture).unwrap().len() > 1000);
}
