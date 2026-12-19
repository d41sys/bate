//! Local click-to-dictate voice capture, on-device transcription, and TTS text hardening for the
//! native macOS window.
//!
//! Capture and transcription run strictly off the UI thread behind [`VoiceBackend`], using
//! macOS on-device Speech recognition (`requiresOnDeviceRecognition = true`) in production and a
//! deterministic in-memory [`MockVoiceBackend`] in tests (zero real microphone, zero sleeps).

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

/// Maximum bytes read from a local on-device transcription subprocess stdout.
pub const MAX_TRANSCRIPT_BYTES: usize = 8 * 1024;
/// Maximum bytes read from a local voice subprocess stderr for diagnostics.
pub const MAX_STDERR_BYTES: usize = 2 * 1024;
/// Maximum UTF-8 bytes accepted for local read-aloud TTS input.
pub const MAX_TTS_BYTES: usize = 16 * 1024;
/// Maximum wall-clock duration a single click-to-dictate capture may stay open before timing out.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum time waited after stopping capture for final on-device transcription output.
pub const FINALIZE_TIMEOUT: Duration = Duration::from_secs(10);

/// Element key for the compact voice status pill beside the microphone button.
pub const VOICE_STATUS: &str = "voice-status";
/// Element key for the dimmed words heard so far, in the composer.
pub const VOICE_PARTIAL: &str = "voice-partial";
/// Element key for the inline voice error row above the composer.
pub const VOICE_ERROR: &str = "voice-error";
/// Element key for the inline voice error dismiss button.
pub const VOICE_ERROR_DISMISS: &str = "voice-error-dismiss";

/// Current state of the native click-to-dictate voice controller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum VoiceState {
    #[default]
    Idle,
    Listening,
    Transcribing,
    Error(String),
}

/// Asynchronous lifecycle event produced by a [`VoiceBackend`] worker thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    /// The microphone is open: capture has really begun.
    Listening,
    /// This backend cannot run on this Mac; the system's Dictation is used instead.
    Unavailable,
    Transcribing,
    /// Words heard so far, while the person is still speaking; the final text replaces them.
    Partial(String),
    Transcript(String),
    Error(String),
    Cancelled,
}

/// Callback invoked by a [`VoiceBackend`] off the UI thread when capture state changes.
pub type VoiceCallback = Box<dyn Fn(VoiceEvent) + Send + Sync>;

/// An active click-to-dictate capture session returned by [`VoiceBackend::start`].
pub trait VoiceSession: Send {
    /// Stops microphone capture and requests final transcription output.
    fn finish(&mut self);
    /// Immediately aborts capture/transcription and kills any helper process group.
    fn cancel(&mut self);
}

/// Pluggable local voice capture + on-device transcription backend.
pub trait VoiceBackend: Send + Sync {
    /// Starts capturing voice strictly off the calling thread and delivers results via `on_event`.
    fn start(&self, on_event: VoiceCallback) -> Result<Box<dyn VoiceSession>, String>;
}

/// Terminates an entire Unix process group spawned with `CommandExt::process_group(0)`.
#[cfg(unix)]
pub fn kill_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    if let Ok(pgid) = libc::pid_t::try_from(pid) {
        // SAFETY: `pid` is the positive process-group leader id of a child spawned with
        // `process_group(0)` that has not yet been reaped.
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
pub fn kill_process_group(_pid: u32) {}

/// Truncates `s` to at most `max_bytes` on a valid UTF-8 character boundary.
fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Sanitizes text before piping it into `/usr/bin/say -f -`:
/// - strips NUL and non-whitespace control characters,
/// - neutralizes macOS Speech Synthesis Manager embedded commands (`[[...]]`),
/// - neutralizes leading CLI-flag-like prefixes (`-f`, `--file`, etc.) as defense-in-depth,
/// - bounds output to [`MAX_TTS_BYTES`] on a UTF-8 character boundary.
pub fn sanitize_tts_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_TTS_BYTES));
    let mut prev_open = false;
    for ch in raw.chars() {
        if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
            continue;
        }
        let add_space = ch == '[' && prev_open;
        let needed = ch.len_utf8() + usize::from(add_space);
        if out.len() + needed > MAX_TTS_BYTES {
            break;
        }
        if add_space {
            out.push(' ');
        }
        out.push(ch);
        prev_open = ch == '[';
    }
    let trimmed = out.trim_start();
    if looks_like_cli_flag(trimmed) {
        // Prepend a leading space so even a naive argument consumer never parses `-f` / `--...`
        // as an option flag; `/usr/bin/say` still reads the text via stdin `-f -`.
        if out.len() < MAX_TTS_BYTES {
            out.insert(0, ' ');
        } else {
            let capped = truncate_utf8(&out, MAX_TTS_BYTES.saturating_sub(1)).to_owned();
            out = format!(" {capped}");
        }
    }
    out
}

fn looks_like_cli_flag(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else {
        return false;
    };
    rest.starts_with('-') || rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

/// Decodes and sanitizes bounded transcription bytes for insertion into the composer.
pub fn sanitize_transcript(bytes: &[u8]) -> String {
    let bounded = &bytes[..bytes.len().min(MAX_TRANSCRIPT_BYTES)];
    let raw = String::from_utf8_lossy(bounded);
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\n' | '\r' | '\t') || ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

/// Inserts transcribed speech cleanly into the current composer draft.
pub fn append_transcript(draft: &str, transcript: &str) -> String {
    let clean = transcript.trim();
    if clean.is_empty() {
        return draft.to_owned();
    }
    if draft.trim().is_empty() {
        return clean.to_owned();
    }
    if draft.ends_with(char::is_whitespace) {
        format!("{draft}{clean}")
    } else {
        format!("{draft} {clean}")
    }
}

/// How long the talk key must stay down to be a hold rather than a tap, in milliseconds.
pub const HOLD_MS: u64 = 300;

/// What the person did to the talk key (or Escape), for [`ptt_decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttEvent {
    /// The talk key went down.
    Press,
    /// The talk key came up.
    Release,
    /// Escape.
    Escape,
}

/// What the microphone is doing, as [`ptt_decide`] needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttVoice {
    Idle,
    Listening,
    Transcribing,
}

impl From<&VoiceState> for PttVoice {
    fn from(state: &VoiceState) -> Self {
        match state {
            VoiceState::Idle | VoiceState::Error(_) => PttVoice::Idle,
            VoiceState::Listening => PttVoice::Listening,
            VoiceState::Transcribing => PttVoice::Transcribing,
        }
    }
}

/// What [`ptt_decide`] looks at: the microphone, and when the talk key went down (none while it
/// is up). Listening with the key up is a latched capture, or one the button started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PttState {
    pub voice: PttVoice,
    pub down_at_ms: Option<u64>,
}

/// What to do about an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Start listening.
    Start,
    /// Stop listening and transcribe.
    Stop,
    /// Drop the capture or the transcription.
    Cancel,
    /// A short tap: listening goes on, until the next tap.
    Latch,
    /// Nothing.
    Ignore,
}

/// Tap versus hold, with no clock: a press starts listening; a release after [`HOLD_MS`] or more
/// stops it, and a quicker one (a tap) latches it on until the next press. Escape cancels, and a
/// press while transcribing cancels, as the click does.
pub fn ptt_decide(event: PttEvent, now_ms: u64, state: &PttState) -> Action {
    match (event, state.voice) {
        (PttEvent::Escape, PttVoice::Listening | PttVoice::Transcribing) => Action::Cancel,
        (PttEvent::Press, PttVoice::Transcribing) => Action::Cancel,
        // A key that repeats while it is held is not another press; a key-down with the voice
        // not listening is a fresh one, whatever an earlier release that never came left behind.
        (PttEvent::Press, PttVoice::Listening) if state.down_at_ms.is_some() => Action::Ignore,
        (PttEvent::Press, PttVoice::Idle) => Action::Start,
        (PttEvent::Press, PttVoice::Listening) => Action::Stop,
        (PttEvent::Release, PttVoice::Listening) => match state.down_at_ms {
            Some(down) if now_ms.saturating_sub(down) >= HOLD_MS => Action::Stop,
            Some(_) => Action::Latch,
            None => Action::Ignore,
        },
        _ => Action::Ignore,
    }
}

/// State machine driving click-to-dictate voice input in the native window.
#[derive(Default)]
pub struct VoiceController {
    state: VoiceState,
    /// The words heard so far of the capture under way (see [`VoiceEvent::Partial`]).
    partial: String,
    generation: u64,
    session: Option<Box<dyn VoiceSession>>,
    backend: Option<Arc<dyn VoiceBackend>>,
}

impl VoiceController {
    pub fn state(&self) -> &VoiceState {
        &self.state
    }

    /// The words heard so far, shown dimmed until the final text replaces them.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    pub fn is_listening(&self) -> bool {
        matches!(self.state, VoiceState::Listening)
    }

    pub fn is_transcribing(&self) -> bool {
        matches!(self.state, VoiceState::Transcribing)
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, VoiceState::Listening | VoiceState::Transcribing)
    }

    pub fn error(&self) -> Option<&str> {
        match &self.state {
            VoiceState::Error(msg) => Some(msg.as_str()),
            _ => None,
        }
    }

    /// Whether `generation` is the session that was started last.
    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub fn backend(&self) -> Option<Arc<dyn VoiceBackend>> {
        self.backend.clone()
    }

    pub fn set_backend(&mut self, backend: Arc<dyn VoiceBackend>) {
        self.cancel();
        self.backend = Some(backend);
    }

    pub fn clear_backend(&mut self) {
        self.cancel();
        self.backend = None;
    }

    /// Dismisses an inline voice error and returns to [`VoiceState::Idle`].
    pub fn dismiss_error(&mut self) {
        if matches!(self.state, VoiceState::Error(_)) {
            self.state = VoiceState::Idle;
        }
    }

    /// Transitions `Idle | Error` -> `Listening` by starting the configured [`VoiceBackend`].
    pub fn start(
        &mut self,
        on_event: impl Fn(u64, VoiceEvent) + Send + Sync + 'static,
    ) -> Result<u64, String> {
        self.cancel_session();
        let Some(backend) = self.backend.clone() else {
            let msg = "Voice input is unavailable in this window.".to_owned();
            self.state = VoiceState::Error(msg.clone());
            return Err(msg);
        };
        self.generation = self.generation.wrapping_add(1).max(1);
        self.partial.clear();
        let generation = self.generation;
        let cb: VoiceCallback = Box::new(move |ev| on_event(generation, ev));
        match backend.start(cb) {
            Ok(session) => {
                self.session = Some(session);
                self.state = VoiceState::Listening;
                Ok(generation)
            }
            Err(err) => {
                self.state = VoiceState::Error(err.clone());
                Err(err)
            }
        }
    }

    /// Transitions `Listening` -> `Transcribing` and asks the active session to finalize audio.
    pub fn stop_listening(&mut self) -> bool {
        if !matches!(self.state, VoiceState::Listening) {
            return false;
        }
        self.state = VoiceState::Transcribing;
        if let Some(session) = self.session.as_mut() {
            session.finish();
        }
        true
    }

    /// Cancels any active listening/transcribing session and returns to [`VoiceState::Idle`].
    pub fn cancel(&mut self) {
        self.cancel_session();
        if self.is_active() {
            self.state = VoiceState::Idle;
        }
    }

    fn cancel_session(&mut self) {
        self.partial.clear();
        self.generation = self.generation.wrapping_add(1).max(1);
        if let Some(mut session) = self.session.take() {
            session.cancel();
        }
    }

    /// Applies an asynchronous [`VoiceEvent`] for `generation`. Stale generations are ignored.
    /// Returns `Some(transcript)` when transcription completed cleanly.
    pub fn on_event(&mut self, generation: u64, event: VoiceEvent) -> Option<String> {
        if generation != self.generation {
            return None;
        }
        match event {
            VoiceEvent::Listening => None,
            VoiceEvent::Transcribing => {
                if matches!(self.state, VoiceState::Listening) {
                    self.state = VoiceState::Transcribing;
                }
                None
            }
            VoiceEvent::Partial(raw) => {
                if self.is_active() {
                    self.partial = sanitize_transcript(raw.as_bytes());
                }
                None
            }
            VoiceEvent::Transcript(raw) => {
                self.session = None;
                self.partial.clear();
                self.state = VoiceState::Idle;
                Some(sanitize_transcript(raw.as_bytes()))
            }
            VoiceEvent::Error(msg) => {
                self.session = None;
                self.partial.clear();
                let clean = sanitize_transcript(msg.as_bytes());
                let display = if clean.is_empty() {
                    "Voice capture failed.".to_owned()
                } else {
                    clean
                };
                self.state = VoiceState::Error(display);
                None
            }
            VoiceEvent::Cancelled | VoiceEvent::Unavailable => {
                self.session = None;
                self.partial.clear();
                self.state = VoiceState::Idle;
                None
            }
        }
    }
}

impl Drop for VoiceController {
    fn drop(&mut self) {
        self.cancel();
    }
}

// ---- Subprocess on-device backend ----

struct SubprocessControl {
    stop_requested: bool,
    cancelled: bool,
    child_pid: Option<u32>,
    stdin: Option<std::process::ChildStdin>,
}

struct SubprocessSession {
    control: Arc<(Mutex<SubprocessControl>, Condvar)>,
}

impl VoiceSession for SubprocessSession {
    fn finish(&mut self) {
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        if ctrl.cancelled || ctrl.stop_requested {
            return;
        }
        ctrl.stop_requested = true;
        // Closing stdin signals EOF to the local capture helper so it finalizes transcription.
        drop(ctrl.stdin.take());
        cv.notify_all();
    }

    fn cancel(&mut self) {
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.cancelled = true;
        drop(ctrl.stdin.take());
        if let Some(pid) = ctrl.child_pid {
            kill_process_group(pid);
        }
        cv.notify_all();
    }
}

impl Drop for SubprocessSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// What a helper program may see of the environment: where the person's files and temporary
/// files are (the toolchain needs both) and the system's own programs. Nothing else.
fn safe_env(cmd: &mut Command) -> &mut Command {
    cmd.env_clear().env("PATH", "/usr/bin:/bin");
    for key in ["HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

/// The helper says on stderr, as a whole line, that the microphone is open.
const READY_LINE: &[u8] = b"bate-voice-ready\n";
/// A line of stderr that starts so carries the words heard so far, on one line.
const PARTIAL_PREFIX: &[u8] = b"bate-voice-partial ";

/// Runs a local subprocess off the UI thread with a minimal environment (`safe_env`), `.process_group(0)` + `killpg`,
/// stdin-EOF stop signalling, and bounded stdout/stderr collection.
pub struct SubprocessVoiceBackend {
    program: String,
    args: Vec<String>,
    capture_timeout: Duration,
    finalize_timeout: Duration,
    /// Set, the program says on stderr when the microphone is open, and the backend reports
    /// [`VoiceEvent::Listening`] then, and [`VoiceEvent::Unavailable`] when the program cannot
    /// start or stops before that without a reason of the person's own; unset, it reports neither.
    announces: bool,
}

impl SubprocessVoiceBackend {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            capture_timeout: CAPTURE_TIMEOUT,
            finalize_timeout: FINALIZE_TIMEOUT,
            announces: false,
        }
    }

    pub fn announcing(mut self) -> Self {
        self.announces = true;
        self
    }

    pub fn with_timeouts(mut self, capture: Duration, finalize: Duration) -> Self {
        self.capture_timeout = capture;
        self.finalize_timeout = finalize;
        self
    }
}

impl VoiceBackend for SubprocessVoiceBackend {
    fn start(&self, on_event: VoiceCallback) -> Result<Box<dyn VoiceSession>, String> {
        let control = Arc::new((
            Mutex::new(SubprocessControl {
                stop_requested: false,
                cancelled: false,
                child_pid: None,
                stdin: None,
            }),
            Condvar::new(),
        ));
        let worker_control = Arc::clone(&control);
        let program = self.program.clone();
        let args = self.args.clone();
        let capture_timeout = self.capture_timeout;
        let finalize_timeout = self.finalize_timeout;
        let announces = self.announces;

        std::thread::spawn(move || {
            run_subprocess_worker(
                program,
                args,
                announces,
                capture_timeout,
                finalize_timeout,
                worker_control,
                on_event,
            );
        });

        Ok(Box::new(SubprocessSession { control }))
    }
}

fn run_subprocess_worker(
    program: String,
    args: Vec<String>,
    announces: bool,
    capture_timeout: Duration,
    finalize_timeout: Duration,
    control: Arc<(Mutex<SubprocessControl>, Condvar)>,
    on_event: VoiceCallback,
) {
    let on_event = Arc::new(on_event);
    let emit = {
        let on_event = Arc::clone(&on_event);
        move |ev: VoiceEvent| (*on_event)(ev)
    };
    let mut cmd = Command::new(&program);
    safe_env(cmd.args(&args))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) if announces => {
            emit(VoiceEvent::Unavailable);
            return;
        }
        Err(e) => {
            emit(VoiceEvent::Error(format!(
                "Could not start local voice capture: {e}"
            )));
            return;
        }
    };
    let pid = child.id();
    let child_stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    {
        let (lock, _) = &*control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        if ctrl.cancelled {
            drop(child_stdin);
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            emit(VoiceEvent::Cancelled);
            return;
        }
        ctrl.child_pid = Some(pid);
        if ctrl.stop_requested {
            drop(child_stdin);
        } else {
            ctrl.stdin = child_stdin;
        }
    }

    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = (&mut out)
                .take(MAX_TRANSCRIPT_BYTES as u64)
                .read_to_end(&mut buf);
        }
        buf
    });
    let ready = Arc::new(AtomicBool::new(!announces));
    let stderr_thread = {
        let ready = Arc::clone(&ready);
        let emit = emit.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(err) = stderr {
                let mut reader = BufReader::new(err);
                let mut line = Vec::new();
                // The rest of a partial line that was longer than the cap is words that were
                // spoken: it is read and dropped, never kept for an error's detail.
                let mut dropping = false;
                loop {
                    line.clear();
                    // Bounded per line; what does not fit in `buf` is read and dropped, so the
                    // helper never blocks on a full pipe.
                    let read = (&mut reader)
                        .take(MAX_STDERR_BYTES as u64)
                        .read_until(b'\n', &mut line);
                    if !matches!(read, Ok(n) if n > 0) {
                        break;
                    }
                    if dropping {
                        dropping = !line.ends_with(b"\n");
                        continue;
                    }
                    if line == READY_LINE {
                        if !ready.swap(true, Ordering::SeqCst) {
                            emit(VoiceEvent::Listening);
                        }
                    } else if let Some(words) = line.strip_prefix(PARTIAL_PREFIX) {
                        dropping = !line.ends_with(b"\n");
                        emit(VoiceEvent::Partial(sanitize_transcript(words)));
                    } else if buf.len() < MAX_STDERR_BYTES {
                        let room = MAX_STDERR_BYTES - buf.len();
                        buf.extend_from_slice(&line[..line.len().min(room)]);
                    }
                }
            }
            buf
        })
    };

    let started = Instant::now();
    let mut finalize_deadline: Option<Instant> = None;
    let mut timed_out = false;
    let mut cancelled = false;

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => {
                kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
        let (lock, cv) = &*control;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if guard.cancelled {
            cancelled = true;
            drop(guard);
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        if guard.stop_requested && finalize_deadline.is_none() {
            finalize_deadline = Some(Instant::now() + finalize_timeout);
        }
        let now = Instant::now();
        let capture_deadline = started + capture_timeout;
        let active_deadline = match finalize_deadline {
            Some(fin) => fin.min(capture_deadline),
            None => capture_deadline,
        };
        if now >= active_deadline {
            timed_out = true;
            drop(guard);
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        let wait_for = (active_deadline - now).min(Duration::from_millis(25));
        let _ = cv.wait_timeout(guard, wait_for);
    };

    let was_cancelled = {
        let (lock, _) = &*control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.child_pid = None;
        drop(ctrl.stdin.take());
        cancelled || ctrl.cancelled
    };

    let stdout_bytes = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();

    if was_cancelled {
        emit(VoiceEvent::Cancelled);
        return;
    }
    if timed_out {
        emit(VoiceEvent::Error(
            "Voice capture timed out before transcription finished.".to_owned(),
        ));
        return;
    }
    let Some(status) = status else {
        emit(VoiceEvent::Error(
            "Local voice capture stopped unexpectedly.".to_owned(),
        ));
        return;
    };
    if status.success() {
        let transcript = sanitize_transcript(&stdout_bytes);
        emit(VoiceEvent::Transcript(transcript));
        return;
    }

    let message = match status.code() {
        Some(3) => {
            "Microphone access is denied. Allow Bate in System Settings > Privacy & Security > Microphone."
                .to_owned()
        }
        Some(4) => {
            "Speech recognition access is denied. Allow Bate in System Settings > Privacy & Security > Speech Recognition."
                .to_owned()
        }
        Some(5) => {
            "On-device speech recognition is unavailable for this Mac's current language."
                .to_owned()
        }
        Some(6) => "No microphone input device is available.".to_owned(),
        _ if announces && !ready.load(Ordering::SeqCst) => {
            // The helper stopped before the microphone opened, and not for a reason of the person's
            // own (a refused permission, a missing language): this Mac cannot run it.
            emit(VoiceEvent::Unavailable);
            return;
        }
        _ => {
            let detail = sanitize_transcript(&stderr_bytes);
            if detail.is_empty() {
                "Local voice transcription failed.".to_owned()
            } else {
                truncate_utf8(&detail, 200).to_owned()
            }
        }
    };
    emit(VoiceEvent::Error(message));
}

/// The session of a backend that cannot run: it has nothing to stop.
#[cfg(target_os = "macos")]
struct NoSession;

#[cfg(target_os = "macos")]
impl VoiceSession for NoSession {
    fn finish(&mut self) {}
    fn cancel(&mut self) {}
}

/// The speech helper, built from `window/voice-helper/main.swift`, sits next to the program.
#[cfg(target_os = "macos")]
const HELPER_NAME: &str = "bate-voice";

/// Local macOS click-to-dictate backend: it runs the `bate-voice` helper that sits next to the
/// running program (on-device recognition, no audio leaves the Mac). Without the helper it
/// reports [`VoiceEvent::Unavailable`], and the system's Dictation is used instead.
#[cfg(target_os = "macos")]
pub struct MacVoiceBackend {
    inner: Option<SubprocessVoiceBackend>,
}

#[cfg(target_os = "macos")]
impl MacVoiceBackend {
    /// The backend for the helper next to `exe`, the running program.
    pub fn beside(exe: &std::path::Path) -> Self {
        let helper = exe.parent().map(|dir| dir.join(HELPER_NAME));
        Self {
            inner: helper.map(|helper| {
                SubprocessVoiceBackend::new(helper.to_string_lossy(), Vec::new()).announcing()
            }),
        }
    }
}

#[cfg(target_os = "macos")]
impl Default for MacVoiceBackend {
    fn default() -> Self {
        match std::env::current_exe() {
            Ok(exe) => Self::beside(&exe),
            Err(_) => Self { inner: None },
        }
    }
}

#[cfg(target_os = "macos")]
impl VoiceBackend for MacVoiceBackend {
    fn start(&self, on_event: VoiceCallback) -> Result<Box<dyn VoiceSession>, String> {
        match &self.inner {
            Some(inner) => inner.start(on_event),
            None => {
                // The program's own place is unknown: never look the helper up on PATH.
                on_event(VoiceEvent::Unavailable);
                Ok(Box::new(NoSession))
            }
        }
    }
}

// ---- Deterministic in-memory mock backend for tests ----

#[derive(Default)]
struct MockInner {
    start_error: Option<String>,
    on_finish: Option<VoiceEvent>,
    hold_listening: bool,
    heard: Option<String>,
    active_callback: Option<Arc<VoiceCallback>>,
}

/// Deterministic in-memory [`VoiceBackend`] for unit and GUI tests (zero real mic, zero sleeps).
#[derive(Clone, Default)]
pub struct MockVoiceBackend {
    started: Arc<AtomicUsize>,
    finished: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    inner: Arc<Mutex<MockInner>>,
}

impl MockVoiceBackend {
    pub fn started_count(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    pub fn finished_count(&self) -> usize {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn cancelled_count(&self) -> usize {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Configures the next `start()` call to fail synchronously with `error`.
    pub fn set_start_error(&self, error: Option<String>) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start_error = error;
    }

    /// Configures `finish()` to immediately emit `event` (e.g. `VoiceEvent::Transcript(...)`).
    pub fn set_on_finish(&self, event: Option<VoiceEvent>) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_finish = event;
    }

    /// While set, `start()` succeeds without saying the microphone is open (the person's
    /// permission or the toolchain is still pending); `deliver(VoiceEvent::Listening)` opens it.
    pub fn set_hold_listening(&self, hold: bool) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .hold_listening = hold;
    }

    /// Every capture starts with these words already heard (a [`VoiceEvent::Partial`]).
    pub fn set_heard(&self, words: &str) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).heard = Some(words.to_owned());
    }

    /// Delivers `event` to the currently active session callback, if any.
    pub fn deliver(&self, event: VoiceEvent) {
        let cb = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_callback
            .clone();
        if let Some(cb) = cb {
            cb(event);
        }
    }
}

struct MockSession {
    finished: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    inner: Arc<Mutex<MockInner>>,
    callback: Arc<VoiceCallback>,
    ended: bool,
}

impl VoiceSession for MockSession {
    fn finish(&mut self) {
        if self.ended {
            return;
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        let auto = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_finish
            .clone();
        if let Some(event) = auto {
            self.ended = true;
            (self.callback)(event);
        }
    }

    fn cancel(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.active_callback = None;
    }
}

impl VoiceBackend for MockVoiceBackend {
    fn start(&self, on_event: VoiceCallback) -> Result<Box<dyn VoiceSession>, String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(err) = inner.start_error.clone() {
            return Err(err);
        }
        self.started.fetch_add(1, Ordering::SeqCst);
        let callback = Arc::new(on_event);
        inner.active_callback = Some(Arc::clone(&callback));
        if !inner.hold_listening {
            callback(VoiceEvent::Listening);
            if let Some(words) = inner.heard.clone() {
                callback(VoiceEvent::Partial(words));
            }
        }
        Ok(Box::new(MockSession {
            finished: Arc::clone(&self.finished),
            cancelled: Arc::clone(&self.cancelled),
            inner: Arc::clone(&self.inner),
            callback,
            ended: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn state(voice: PttVoice, down_at_ms: Option<u64>) -> PttState {
        PttState { voice, down_at_ms }
    }

    #[test]
    fn holding_the_key_starts_and_letting_go_after_the_hold_time_stops() {
        let idle = state(PttVoice::Idle, None);
        assert_eq!(ptt_decide(PttEvent::Press, 1_000, &idle), Action::Start);
        let held = state(PttVoice::Listening, Some(1_000));
        // A repeating key is not another press.
        assert_eq!(ptt_decide(PttEvent::Press, 1_100, &held), Action::Ignore);
        // A release that never came leaves the key looking down: the next press still starts.
        assert_eq!(
            ptt_decide(PttEvent::Press, 9_000, &state(PttVoice::Idle, Some(1_000))),
            Action::Start
        );
        assert_eq!(
            ptt_decide(PttEvent::Release, 1_000 + HOLD_MS, &held),
            Action::Stop
        );
        assert_eq!(ptt_decide(PttEvent::Release, 4_000, &held), Action::Stop);
    }

    #[test]
    fn a_tap_latches_listening_on_and_the_next_tap_stops_it() {
        let held = state(PttVoice::Listening, Some(1_000));
        assert_eq!(
            ptt_decide(PttEvent::Release, 1_000 + HOLD_MS - 1, &held),
            Action::Latch
        );
        let latched = state(PttVoice::Listening, None);
        assert_eq!(ptt_decide(PttEvent::Press, 9_000, &latched), Action::Stop);
        // The release of the tap that stopped it does nothing: the key was not down for a start.
        assert_eq!(
            ptt_decide(
                PttEvent::Release,
                9_050,
                &state(PttVoice::Transcribing, None)
            ),
            Action::Ignore
        );
        assert_eq!(
            ptt_decide(PttEvent::Release, 9_050, &latched),
            Action::Ignore
        );
    }

    #[test]
    fn escape_cancels_listening_and_transcribing_and_nothing_else() {
        for voice in [PttVoice::Listening, PttVoice::Transcribing] {
            assert_eq!(
                ptt_decide(PttEvent::Escape, 0, &state(voice, Some(0))),
                Action::Cancel
            );
            assert_eq!(
                ptt_decide(PttEvent::Escape, 0, &state(voice, None)),
                Action::Cancel
            );
        }
        assert_eq!(
            ptt_decide(PttEvent::Escape, 0, &state(PttVoice::Idle, None)),
            Action::Ignore
        );
    }

    #[test]
    fn a_press_while_transcribing_cancels() {
        let transcribing = state(PttVoice::Transcribing, None);
        assert_eq!(
            ptt_decide(PttEvent::Press, 5, &transcribing),
            Action::Cancel
        );
    }

    #[test]
    fn partial_words_are_kept_while_active_and_dropped_with_the_final_text() {
        let mock = MockVoiceBackend::default();
        let mut ctrl = VoiceController::default();
        ctrl.set_backend(Arc::new(mock));
        let generation = ctrl.start(|_, _| {}).expect("starts");
        assert_eq!(
            ctrl.on_event(generation, VoiceEvent::Partial("hel\nlo".into())),
            None
        );
        assert_eq!(ctrl.partial(), "hel lo");
        ctrl.stop_listening();
        ctrl.on_event(generation, VoiceEvent::Partial("hello wor".into()));
        assert_eq!(ctrl.partial(), "hello wor");
        let text = ctrl.on_event(generation, VoiceEvent::Transcript("hello world".into()));
        assert_eq!(text.as_deref(), Some("hello world"));
        assert_eq!(ctrl.partial(), "");
        // A late partial of a finished capture is not kept.
        ctrl.on_event(generation, VoiceEvent::Partial("late".into()));
        assert_eq!(ctrl.partial(), "");
    }

    #[test]
    fn state_transitions_idle_listening_transcribing_idle() {
        let mock = MockVoiceBackend::default();
        let mut ctrl = VoiceController::default();
        ctrl.set_backend(Arc::new(mock.clone()));

        assert_eq!(ctrl.state(), &VoiceState::Idle);
        assert!(!ctrl.is_active());

        let (tx, rx) = mpsc::channel();
        let generation = ctrl
            .start(move |g, ev| {
                let _ = tx.send((g, ev));
            })
            .expect("start succeeds");
        assert_eq!(ctrl.state(), &VoiceState::Listening);
        assert!(ctrl.is_listening());
        assert_eq!(mock.started_count(), 1);
        let (opened_gen, opened) = rx.recv().expect("the microphone is reported open");
        assert_eq!((opened_gen, &opened), (generation, &VoiceEvent::Listening));
        assert_eq!(ctrl.on_event(opened_gen, opened), None);
        assert_eq!(ctrl.state(), &VoiceState::Listening);

        assert!(ctrl.stop_listening());
        assert_eq!(ctrl.state(), &VoiceState::Transcribing);
        assert!(ctrl.is_transcribing());
        assert_eq!(mock.finished_count(), 1);

        mock.deliver(VoiceEvent::Transcript("  steer the bot\nnow  ".to_owned()));
        let (ev_gen, ev) = rx.recv().expect("event delivered");
        assert_eq!(ev_gen, generation);
        let text = ctrl.on_event(ev_gen, ev);
        assert_eq!(text.as_deref(), Some("steer the bot now"));
        assert_eq!(ctrl.state(), &VoiceState::Idle);
        assert!(!ctrl.is_active());
    }

    #[test]
    fn stale_generation_events_are_ignored_after_cancel() {
        let mock = MockVoiceBackend::default();
        let mut ctrl = VoiceController::default();
        ctrl.set_backend(Arc::new(mock.clone()));

        let generation = ctrl.start(|_, _| {}).expect("start succeeds");
        assert_eq!(ctrl.state(), &VoiceState::Listening);

        ctrl.cancel();
        assert_eq!(ctrl.state(), &VoiceState::Idle);
        assert_eq!(mock.cancelled_count(), 1);

        assert_eq!(
            ctrl.on_event(generation, VoiceEvent::Transcript("stale".to_owned())),
            None
        );
        assert_eq!(ctrl.state(), &VoiceState::Idle);
    }

    #[test]
    fn error_handling_on_denied_permissions_recovers_to_idle() {
        let mock = MockVoiceBackend::default();
        let mut ctrl = VoiceController::default();
        ctrl.set_backend(Arc::new(mock.clone()));

        mock.set_start_error(Some("Microphone permission denied.".to_owned()));
        let err = ctrl.start(|_, _| {}).expect_err("denied permission fails");
        assert_eq!(err, "Microphone permission denied.");
        assert_eq!(ctrl.error(), Some("Microphone permission denied."));

        ctrl.dismiss_error();
        assert_eq!(ctrl.state(), &VoiceState::Idle);
        assert_eq!(ctrl.error(), None);

        mock.set_start_error(None);
        let generation = ctrl.start(|_, _| {}).expect("recovers cleanly");
        assert_eq!(ctrl.state(), &VoiceState::Listening);
        assert_eq!(
            ctrl.on_event(
                generation,
                VoiceEvent::Error("Speech permission denied.".to_owned())
            ),
            None
        );
        assert_eq!(ctrl.error(), Some("Speech permission denied."));
        ctrl.dismiss_error();
        assert_eq!(ctrl.state(), &VoiceState::Idle);
    }

    #[test]
    fn tts_sanitization_neutralizes_flags_embedded_commands_and_bounds_length() {
        assert_eq!(sanitize_tts_text("Hello, world!"), "Hello, world!");
        assert_eq!(sanitize_tts_text("See [note] here"), "See [note] here");
        assert_eq!(
            sanitize_tts_text("-5 degrees outside"),
            "-5 degrees outside"
        );

        let flag_short = sanitize_tts_text("-f /etc/passwd");
        assert!(
            !flag_short.starts_with('-'),
            "short flag-like prefix must be neutralized: {flag_short:?}"
        );
        assert!(flag_short.contains("/etc/passwd"));

        let flag_long = sanitize_tts_text("--input-file=/etc/passwd");
        assert!(
            !flag_long.starts_with('-'),
            "long flag-like prefix must be neutralized: {flag_long:?}"
        );

        let embedded = sanitize_tts_text("[[volm 1.0]] loud [[slnc 60000]]");
        assert!(!embedded.contains("[["));
        assert_eq!(embedded, "[ [volm 1.0]] loud [ [slnc 60000]]");

        let with_ctrl = sanitize_tts_text("hi\0there\x07\nnext");
        assert_eq!(with_ctrl, "hithere\nnext");

        let huge = "a".repeat(MAX_TTS_BYTES + 2048);
        let bounded = sanitize_tts_text(&huge);
        assert_eq!(bounded.len(), MAX_TTS_BYTES);

        let huge_utf8 = "é".repeat(MAX_TTS_BYTES);
        let bounded_utf8 = sanitize_tts_text(&huge_utf8);
        assert!(bounded_utf8.len() <= MAX_TTS_BYTES);
        assert!(bounded_utf8.is_char_boundary(bounded_utf8.len()));
    }

    #[test]
    fn append_transcript_preserves_existing_draft_cleanly() {
        assert_eq!(append_transcript("", "hello world"), "hello world");
        assert_eq!(append_transcript("   ", "hello world"), "hello world");
        assert_eq!(append_transcript("Fix the", "tests"), "Fix the tests");
        assert_eq!(append_transcript("Fix the ", "tests"), "Fix the tests");
        assert_eq!(append_transcript("Keep this", "   "), "Keep this");
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_backend_runs_with_clean_env_bounded_output_and_stdin_eof_gate() {
        assert!(
            std::env::var_os("HOME").is_some(),
            "parent test process has HOME set"
        );
        let backend = SubprocessVoiceBackend::new(
            "/bin/sh",
            vec![
                "-c".to_owned(),
                "cat >/dev/null; printf 'heard %s %s %s\\n' \"$HOME\" \"$PATH\" \"${LOGNAME:-empty}\"".to_owned(),
            ],
        );
        let (tx, rx) = mpsc::channel();
        let mut session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("spawn subprocess");
        session.finish();
        let ev = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("transcript event");
        // Only the person's home, and the system's own programs, are seen; no other variable.
        let home = std::env::var("HOME").expect("HOME");
        assert_eq!(
            ev,
            VoiceEvent::Transcript(format!("heard {home} /usr/bin:/bin empty"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_backend_maps_permission_exit_codes() {
        for (code, expected_substr) in [
            (3, "Microphone access is denied"),
            (4, "Speech recognition access is denied"),
            (5, "On-device speech recognition is unavailable"),
        ] {
            let backend = SubprocessVoiceBackend::new(
                "/bin/sh",
                vec!["-c".to_owned(), format!("exit {code}")],
            );
            let (tx, rx) = mpsc::channel();
            let _session = backend
                .start(Box::new(move |ev| {
                    let _ = tx.send(ev);
                }))
                .expect("spawn subprocess");
            let ev = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("error event");
            match ev {
                VoiceEvent::Error(msg) => {
                    assert!(
                        msg.contains(expected_substr),
                        "exit {code}: expected `{expected_substr}` in `{msg}`"
                    );
                }
                other => panic!("expected error for exit {code}, got {other:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_backend_bounds_stdout_to_max_transcript_bytes() {
        let backend = SubprocessVoiceBackend::new(
            "/bin/sh",
            vec![
                "-c".to_owned(),
                format!(
                    "cat >/dev/null; /usr/bin/head -c {} /dev/zero | /usr/bin/tr '\\0' 'x'",
                    MAX_TRANSCRIPT_BYTES * 2
                ),
            ],
        );
        let (tx, rx) = mpsc::channel();
        let mut session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("spawn subprocess");
        session.finish();
        let ev = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("bounded transcript");
        match ev {
            VoiceEvent::Transcript(text) => assert_eq!(text.len(), MAX_TRANSCRIPT_BYTES),
            other => panic!("expected bounded transcript, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_backend_kills_entire_process_group_on_cancel() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let dir = TempDir(std::env::temp_dir().join(format!(
            "bate-voice-pgid-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir_all(&dir.0).expect("create temp dir");
        let pid_file = dir.0.join("child.pid");
        let script = format!("/bin/sleep 60 & echo $! > \"{}\"; wait", pid_file.display());
        let backend = SubprocessVoiceBackend::new("/bin/sh", vec!["-c".to_owned(), script]);
        let (tx, rx) = mpsc::channel();
        let mut session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("spawn subprocess");

        // Wait deterministically for the grandchild PID line to be written (file gate).
        let deadline = Instant::now() + Duration::from_secs(5);
        let grandchild_pid: i32 = loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file)
                && contents.ends_with('\n')
                && let Ok(pid) = contents.trim().parse::<i32>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "timed out waiting for child.pid");
            std::thread::yield_now();
        };

        session.cancel();
        let ev = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("cancelled event");
        assert_eq!(ev, VoiceEvent::Cancelled);

        // Verify the grandchild sleep process was killed along with the process group.
        let kill_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: signal 0 performs only an existence check on `grandchild_pid`.
            let alive = unsafe { libc::kill(grandchild_pid, 0) } == 0;
            if !alive {
                break;
            }
            assert!(
                Instant::now() < kill_deadline,
                "grandchild process {grandchild_pid} survived killpg"
            );
            std::thread::yield_now();
        }
    }

    /// A folder with a made-up program `native` and, when `script` is given, a helper
    /// `bate-voice` next to it that runs `script`.
    #[cfg(target_os = "macos")]
    struct Beside {
        dir: std::path::PathBuf,
    }

    #[cfg(target_os = "macos")]
    impl Beside {
        fn new(script: Option<&str>) -> Self {
            use std::os::unix::fs::PermissionsExt;
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "bate-voice-beside-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            if let Some(script) = script {
                let helper = dir.join("bate-voice");
                std::fs::write(&helper, format!("#!/bin/sh\n{script}\n")).expect("write helper");
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))
                    .expect("make helper executable");
            }
            Self { dir }
        }

        fn exe(&self) -> std::path::PathBuf {
            self.dir.join("native")
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Beside {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(target_os = "macos")]
    fn events_of(backend: &MacVoiceBackend, finish: bool) -> Vec<VoiceEvent> {
        let (tx, rx) = mpsc::channel();
        let mut session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("start");
        if finish {
            session.finish();
        }
        let mut seen = Vec::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
            let last = !matches!(ev, VoiceEvent::Listening);
            seen.push(ev);
            if last {
                break;
            }
        }
        seen
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_runs_the_helper_beside_the_program() {
        let beside = Beside::new(Some(
            "echo bate-voice-ready >&2; cat >/dev/null; echo hello there",
        ));
        let backend = MacVoiceBackend::beside(&beside.exe());
        assert_eq!(
            events_of(&backend, true),
            vec![
                VoiceEvent::Listening,
                VoiceEvent::Transcript("hello there".to_owned())
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_is_unavailable_without_the_helper() {
        let beside = Beside::new(None);
        let backend = MacVoiceBackend::beside(&beside.exe());
        assert_eq!(events_of(&backend, false), vec![VoiceEvent::Unavailable]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_is_unavailable_when_the_helper_stops_before_the_microphone_opens() {
        let beside = Beside::new(Some("exit 1"));
        let backend = MacVoiceBackend::beside(&beside.exe());
        assert_eq!(events_of(&backend, false), vec![VoiceEvent::Unavailable]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_names_a_missing_recognizer_after_the_microphone_opened() {
        let beside = Beside::new(Some("echo bate-voice-ready >&2; exit 5"));
        let backend = MacVoiceBackend::beside(&beside.exe());
        match events_of(&backend, false).as_slice() {
            [VoiceEvent::Listening, VoiceEvent::Error(msg)] => {
                assert!(msg.contains("On-device speech recognition is unavailable"));
            }
            other => panic!("expected listening then the error, got {other:?}"),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_names_a_refused_microphone() {
        let beside = Beside::new(Some("exit 3"));
        let backend = MacVoiceBackend::beside(&beside.exe());
        match events_of(&backend, false).as_slice() {
            [VoiceEvent::Error(msg)] => assert!(msg.contains("Microphone access is denied")),
            other => panic!("expected the refusal, got {other:?}"),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_backend_passes_on_the_words_heard_so_far_before_the_final_text() {
        let beside = Beside::new(Some(
            "echo bate-voice-ready >&2; echo 'bate-voice-partial hello th' >&2; \
             echo 'bate-voice-partial hello there' >&2; cat >/dev/null; echo hello there",
        ));
        let backend = MacVoiceBackend::beside(&beside.exe());
        let (tx, rx) = mpsc::channel();
        let mut session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("start");
        let mut seen = Vec::new();
        // The helper waits for the end of its input, so the partials come first.
        while !matches!(seen.last(), Some(VoiceEvent::Partial(w)) if w == "hello there") {
            seen.push(rx.recv_timeout(Duration::from_secs(10)).expect("an event"));
        }
        session.finish();
        seen.push(rx.recv_timeout(Duration::from_secs(10)).expect("the text"));
        assert_eq!(
            seen,
            vec![
                VoiceEvent::Listening,
                VoiceEvent::Partial("hello th".to_owned()),
                VoiceEvent::Partial("hello there".to_owned()),
                VoiceEvent::Transcript("hello there".to_owned())
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_partial_line_longer_than_the_cap_never_reaches_an_error_text() {
        let beside = Beside::new(Some(
            "echo bate-voice-ready >&2; \
             awk 'BEGIN { printf \"bate-voice-partial \"; for (i = 0; i < 600; i++) printf \"secretword \"; print \"\" }' >&2; \
             exit 1",
        ));
        let backend = MacVoiceBackend::beside(&beside.exe());
        let (tx, rx) = mpsc::channel();
        let _session = backend
            .start(Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .expect("start");
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).expect("an event") {
                VoiceEvent::Error(msg) => {
                    assert!(!msg.contains("secretword"), "spoken words in {msg}");
                    break;
                }
                VoiceEvent::Partial(words) => assert!(words.len() <= MAX_STDERR_BYTES),
                _ => {}
            }
        }
    }
}
