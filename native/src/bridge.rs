//! The window's one connection to the service: lines of JSON over the service's socket. The
//! window sends a line and receives the next one; it never sees the socket. When the service
//! goes away the bridge connects again, and the service's new `hello` tells the window.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// Most bytes of one line from the service (a transcript entry may be large).
const MAX_LINE: usize = proto::MAX_EVENT_FRAME;
/// How long to wait before trying the socket again.
const RETRY: Duration = Duration::from_millis(500);
/// How long `ask` waits for the service to say something.
const ASK_LIMIT: Duration = Duration::from_secs(10);

/// What is called, on the connection's thread, when a line comes to an inbox that was empty.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Bridge {
    /// The connection lines are sent on; `None` while there is none.
    to: Arc<Mutex<Option<UnixStream>>>,
    /// Set when its window is gone: no connecting again.
    stopped: Arc<AtomicBool>,
    lines: Arc<Lines>,
    /// The socket it connects to: another window of the app connects to the same one.
    socket: PathBuf,
}

/// The lines that came and are not yet taken, and who to tell when there are some.
struct Lines {
    inbox: Mutex<Inbox>,
    arrived: Condvar,
}

#[derive(Default)]
struct Inbox {
    waiting: VecDeque<String>,
    /// The bridge was stopped: what is waiting can be taken, and no more will come.
    closed: bool,
    wake: Option<Wake>,
}

impl Lines {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn new() -> Lines {
        Lines {
            inbox: Mutex::new(Inbox::default()),
            arrived: Condvar::new(),
        }
    }

    /// Puts a line in; the wake is called for the one that finds the inbox empty, so a burst of
    /// lines is one wake, and the taker that empties the inbox is woken again by the next line.
    fn push(&self, line: String) {
        let wake = {
            let mut inbox = self.lock();
            let first = inbox.waiting.is_empty();
            inbox.waiting.push_back(line);
            self.arrived.notify_one();
            if first { inbox.wake.clone() } else { None }
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    fn close(&self) {
        self.lock().closed = true;
        self.arrived.notify_all();
    }
}

impl Bridge {
    /// Connects to `socket` now and whenever the connection ends, on a thread of its own.
    pub fn start(socket: PathBuf) -> Bridge {
        let to = Arc::new(Mutex::new(None::<UnixStream>));
        let lines = Arc::new(Lines::new());
        let writer = to.clone();
        let inbox = lines.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let at = socket.clone();
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok(stream) = UnixStream::connect(&socket) else {
                    thread::sleep(RETRY);
                    continue;
                };
                {
                    // Checked under the lock `stop` takes: a stop now is seen, or sees this stream.
                    let mut to = writer.lock().unwrap_or_else(|e| e.into_inner());
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    *to = stream.try_clone().ok();
                }
                let mut reader = BufReader::new(stream);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    let read = (&mut reader)
                        .take(MAX_LINE as u64)
                        .read_until(b'\n', &mut line);
                    match read {
                        Ok(n) if n > 0 && line.last() == Some(&b'\n') => {}
                        // Ended, broken, or too long: this connection is over.
                        _ => break,
                    }
                    line.pop();
                    // The bytes become the line as they are; a conversation's history is one line of
                    // megabytes, which is not copied, and its buffer does not stay for the next.
                    let bytes = std::mem::take(&mut line);
                    let text = String::from_utf8(bytes)
                        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                    inbox.push(text);
                }
                *writer.lock().unwrap_or_else(|e| e.into_inner()) = None;
                thread::sleep(RETRY);
            }
        });
        Bridge {
            to,
            stopped,
            lines,
            socket: at,
        }
    }

    /// The socket this bridge connects to.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Ends the connection for good; a `recv` waiting returns an error once what came is taken.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(stream) = self.to.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.lines.close();
    }

    /// Sends one line to the service.
    pub fn send(&self, line: &str) -> Result<(), String> {
        if line.contains(['\n', '\r']) {
            return Err("a line may not hold a line break".into());
        }
        if line.len() + 1 > proto::MAX_WINDOW_FRAME {
            return Err(format!(
                "a line may be {} bytes",
                proto::MAX_WINDOW_FRAME - 1
            ));
        }
        let mut to = self.to.lock().unwrap_or_else(|e| e.into_inner());
        let Some(stream) = to.as_mut() else {
            return Err("not connected to the service".into());
        };
        let sent = stream.write_all(format!("{line}\n").as_bytes());
        sent.map_err(|e: io::Error| format!("not sent: {e}"))
    }

    /// Waits for the next line from the service.
    pub fn recv(&self) -> Result<String, String> {
        let mut inbox = self.lines.lock();
        loop {
            if let Some(line) = inbox.waiting.pop_front() {
                return Ok(line);
            }
            if inbox.closed {
                return Err("the bridge stopped".to_owned());
            }
            inbox = self
                .lines
                .arrived
                .wait(inbox)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The next line if one has come, without waiting.
    pub fn try_recv(&self) -> Option<String> {
        self.lines.lock().waiting.pop_front()
    }

    /// What is called when a line comes to an empty inbox, and now if one is already waiting: the
    /// window's way of hearing of lines without looking for them. A taker that goes on until
    /// `try_recv` says there is none is woken again by every line after that.
    pub fn on_lines(&self, wake: impl Fn() + Send + Sync + 'static) {
        let wake: Wake = Arc::new(wake);
        let waiting = {
            let mut inbox = self.lines.lock();
            inbox.wake = Some(wake.clone());
            !inbox.waiting.is_empty()
        };
        if waiting {
            wake();
        }
    }
}

/// For work of the shell's own, with no page behind it (the answer a notification's button gives):
/// says `hello` on a connection of its own, sends `requests` (each a `type` and its fields) and
/// returns each one's response frame, in order. Gives up after `ASK_LIMIT` overall.
pub fn ask(socket: &Path, requests: &[Value]) -> Result<Vec<Value>, String> {
    ask_with_limit(socket, requests, ASK_LIMIT)
}

fn ask_with_limit(
    socket: &Path,
    requests: &[Value],
    limit: Duration,
) -> Result<Vec<Value>, String> {
    let stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    let failed = |e: io::Error| e.to_string();
    let deadline = Instant::now() + limit;
    stream.set_read_timeout(Some(limit)).map_err(failed)?;
    stream.set_write_timeout(Some(limit)).map_err(failed)?;
    // Id 0 is the `hello`; the requests are 1, 2, ...
    let mut lines = vec![json!({"id": 0, "type": "hello", "protocol": 1})];
    for (n, request) in requests.iter().enumerate() {
        let mut request = request.clone();
        request["id"] = json!(n + 1);
        lines.push(request);
    }
    let mut out = String::new();
    for line in &lines {
        out.push_str(&line.to_string());
        out.push('\n');
    }
    (&stream).write_all(out.as_bytes()).map_err(failed)?;

    let mut replies: Vec<Option<Value>> = vec![None; lines.len()];
    let mut reader = BufReader::new(&stream);
    let mut line = Vec::new();
    while replies.iter().any(Option::is_none) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("the service did not answer in time".into());
        }
        if reader.buffer().is_empty() {
            // macOS returns EINVAL from setsockopt(SO_RCVTIMEO) once the peer has closed a Unix
            // socket; ignore EINVAL so buffered bytes and EOF are still read cleanly.
            let timeout = remaining.max(Duration::from_millis(1));
            if let Err(e) = stream.set_read_timeout(Some(timeout))
                && e.kind() != io::ErrorKind::InvalidInput
            {
                return Err(failed(e));
            }
        }
        line.clear();
        let read = (&mut reader)
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut line)
            .map_err(failed)?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Err("the service closed the connection".into());
        }
        // Events and anything else that is not a reply to these are skipped.
        let Ok(frame) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if frame["type"] == "response"
            && let Some(slot) = frame["id"]
                .as_u64()
                .and_then(|n| replies.get_mut(n as usize))
        {
            *slot = Some(frame);
        }
    }
    let mut replies = replies.into_iter().flatten();
    if replies.next().is_none_or(|hello| hello["success"] != true) {
        return Err("the service did not take hello".into());
    }
    Ok(replies.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn listen(path: &PathBuf) -> UnixListener {
        let _ = std::fs::remove_file(path);
        UnixListener::bind(path).unwrap()
    }

    #[test]
    fn lines_pass_both_ways_and_the_bridge_connects_again() {
        let dir = std::env::temp_dir().join(format!("bate-bridge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s.sock");
        // Not listening yet: the bridge keeps trying.
        let bridge = Bridge::start(socket.clone());
        assert_eq!(
            bridge.send("{}"),
            Err("not connected to the service".into())
        );

        let listener = listen(&socket);
        let (mut service, _) = listener.accept().unwrap();
        service
            .write_all(b"{\"type\":\"hello\"}\n{\"n\":1}\n")
            .unwrap();
        assert_eq!(bridge.recv().unwrap(), r#"{"type":"hello"}"#);
        assert_eq!(bridge.recv().unwrap(), r#"{"n":1}"#);
        bridge.send(r#"{"id":1,"type":"hello"}"#).unwrap();
        let mut got = String::new();
        BufReader::new(&service).read_line(&mut got).unwrap();
        assert_eq!(got, "{\"id\":1,\"type\":\"hello\"}\n");

        // One line is one frame.
        assert!(bridge.send("{}\n{}").is_err());
        assert!(bridge.send(&"x".repeat(proto::MAX_WINDOW_FRAME)).is_err());

        // The service stops and starts again: the window hears its new hello.
        drop(service);
        drop(listener);
        let listener = listen(&socket);
        let (mut service, _) = listener.accept().unwrap();
        service
            .write_all(b"{\"type\":\"hello\",\"again\":true}\n")
            .unwrap();
        assert_eq!(bridge.recv().unwrap(), r#"{"type":"hello","again":true}"#);

        // Its window closed: the connection ends for good, and a waiting `recv` returns.
        bridge.stop();
        assert!(bridge.recv().is_err());
        listener.set_nonblocking(true).unwrap();
        thread::sleep(RETRY * 3);
        assert!(listener.accept().is_err(), "it connected again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_burst_of_lines_is_one_wake_and_the_next_line_after_it_is_taken_wakes_again() {
        use std::sync::atomic::AtomicUsize;
        let lines = Lines::new();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = wakes.clone();
        lines.lock().wake = Some(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        for n in 0..500 {
            lines.push(n.to_string());
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake for the burst");
        let taken: Vec<String> = std::iter::from_fn(|| lines.lock().waiting.pop_front()).collect();
        assert_eq!(taken, (0..500).map(|n| n.to_string()).collect::<Vec<_>>());
        lines.push("next".into());
        assert_eq!(wakes.load(Ordering::SeqCst), 2, "empty, so it wakes again");
    }

    #[test]
    fn ask_says_hello_sends_its_requests_and_returns_each_reply_in_order() {
        let dir = std::env::temp_dir().join(format!("bate-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s.sock");
        let listener = listen(&socket);
        let service = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(b"{\"type\":\"hello\"}\n").unwrap();
            let mut seen = Vec::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            for _ in 0..3 {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                seen.push(serde_json::from_str::<Value>(&line).unwrap());
            }
            // An event between, and the replies out of order: ids match them.
            for id in [2, 0, 1] {
                stream.write_all(b"{\"type\":\"bots_changed\"}\n").unwrap();
                let reply =
                    json!({"type": "response", "id": id, "success": true, "data": {"n": id}});
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
            seen
        });
        let replies = ask(
            &socket,
            &[
                json!({"type": "answer", "question": "q1"}),
                json!({"type": "list_attention"}),
            ],
        )
        .unwrap();
        assert_eq!(
            replies
                .iter()
                .map(|r| r["data"]["n"].clone())
                .collect::<Vec<_>>(),
            [1, 2]
        );
        let seen = service.join().unwrap();
        assert_eq!(seen[0], json!({"id": 0, "type": "hello", "protocol": 1}));
        assert_eq!(
            seen[1],
            json!({"id": 1, "type": "answer", "question": "q1"})
        );
        assert_eq!(seen[2], json!({"id": 2, "type": "list_attention"}));

        // No service: an error, not a hang.
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ask(&socket, &[]).is_err());
    }

    #[test]
    fn ask_times_out_within_overall_deadline_despite_continuous_events() {
        let dir = std::env::temp_dir().join(format!("bate-ask-deadline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s.sock");
        let listener = listen(&socket);
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let service = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            for _ in 0..2 {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
            }
            let hello = json!({"type": "response", "id": 0, "success": true});
            if stream.write_all(format!("{hello}\n").as_bytes()).is_err() {
                return;
            }
            while !stop.load(Ordering::Relaxed) {
                if stream.write_all(b"{\"type\":\"bots_changed\"}\n").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });

        let started = Instant::now();
        let result = ask_with_limit(
            &socket,
            &[json!({"type": "list_attention"})],
            Duration::from_millis(150),
        );
        let elapsed = started.elapsed();

        done.store(true, Ordering::Relaxed);
        service.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(result.is_err(), "expected overall deadline timeout");
        assert!(
            elapsed < Duration::from_secs(1),
            "ask hung past overall deadline: {elapsed:?}"
        );
    }
}
