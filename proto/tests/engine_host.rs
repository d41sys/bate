use proto::{Engine, Event, Op, TurnEnd};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

// A fake engine: says ready, answers every request, replies "pong" to a prompt, exits on stop.
const FAKE_ENGINE: &str = r#"#!/bin/sh
echo '{"type":"ready","protocol":1}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
  echo "{\"type\":\"response\",\"id\":\"$id\"}"
  case "$line" in
    *'"type":"prompt"'*) echo '{"type":"text","delta":"pong"}'; echo '{"type":"turn_end","reason":"done"}' ;;
    *'"type":"stop"'*) exit 0 ;;
  esac
done
"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct EngineGuard(Engine);

impl std::ops::Deref for EngineGuard {
    type Target = Engine;

    fn deref(&self) -> &Engine {
        &self.0
    }
}

impl std::ops::DerefMut for EngineGuard {
    fn deref_mut(&mut self) -> &mut Engine {
        &mut self.0
    }
}

impl Drop for EngineGuard {
    fn drop(&mut self) {
        let _ = self.0.child.kill();
        let _ = self.0.child.wait();
    }
}

/// Builds a relative path from `from` to `to` (both canonical absolute paths).
fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_comps: Vec<_> = from.components().collect();
    let to_comps: Vec<_> = to.components().collect();
    let common = from_comps
        .iter()
        .zip(&to_comps)
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = PathBuf::new();
    for _ in common..from_comps.len() {
        rel.push("..");
    }
    for comp in &to_comps[common..] {
        rel.push(comp.as_os_str());
    }
    rel
}

#[test]
fn the_service_runs_the_engine_named_by_appd_engine_over_stdio() {
    // A misbehaving engine would block `recv` forever; fail instead of hanging `cargo test`.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(10));
        eprintln!("engine test timed out");
        // Watchdog thread: force-exit a wedged test binary so `cargo test` cannot hang.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(1);
    });
    // The script lives in a temporary folder outside the source tree and is named by a path
    // relative to this test's working directory; the engine runs in another folder.
    let script_dir = TempDir::new("proto-engine");
    let script_path = script_dir.canonicalize().unwrap().join("fake-engine");
    fs::write(&script_path, FAKE_ENGINE).unwrap();
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let rel_script = relative_path(&cwd, &script_path);
    assert!(rel_script.is_relative());
    assert!(rel_script.components().count() > 1);
    let workdir = TempDir::new("proto-bot");
    // SAFETY: the only test in this binary, so no other thread reads the environment.
    unsafe { std::env::set_var("APPD_ENGINE", &rel_script) };

    let program = proto::engine_program();
    assert!(
        program.is_absolute(),
        "expected relative APPD_ENGINE to resolve against cwd, got {program:?}"
    );
    assert_eq!(fs::canonicalize(&program).unwrap(), script_path);

    let mut engine = EngineGuard(Engine::spawn(&program, &workdir).unwrap());
    assert_eq!(
        engine.output.recv().unwrap(),
        Some(Event::Ready { protocol: 1 })
    );

    engine
        .input
        .send(
            "1",
            &Op::Prompt {
                nonce: "n1".into(),
                text: "ping".into(),
                check: false,
                check_back: false,
                routine: false,
                mode: proto::TurnMode::Act,
                ephemeral: false,
                output_schema: None,
                pictures: proto::pictures::Maker::Nobody,
                search: proto::sources::Searcher::Nobody,
            },
        )
        .unwrap();
    assert_eq!(
        engine.output.recv().unwrap(),
        Some(Event::Response {
            id: "1".into(),
            error: None
        })
    );
    assert_eq!(
        engine.output.recv().unwrap(),
        Some(Event::Text {
            delta: "pong".into()
        })
    );
    assert_eq!(
        engine.output.recv().unwrap(),
        Some(Event::TurnEnd {
            reason: TurnEnd::Done,
            error: None
        })
    );

    engine.input.send("2", &Op::Stop).unwrap();
    assert_eq!(
        engine.output.recv().unwrap(),
        Some(Event::Response {
            id: "2".into(),
            error: None
        })
    );
    assert_eq!(engine.output.recv().unwrap(), None);
    assert!(engine.child.wait().unwrap().success());
}
