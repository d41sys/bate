use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn window_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../window")
}

fn read_window_file(rel: &str) -> String {
    let path = window_dir().join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn shell_scripts_pass_sh_syntax_check() {
    for rel in [
        "sign-dev.sh",
        "bundle.sh",
        "dev-identity.sh",
        "smoke-bundle.sh",
        "release.sh",
        "trial.sh",
        "speech-models.sh",
        "icons/make.sh",
        "voice-helper/build.sh",
        "../helper/bundle.sh",
        "trial/imessage-send",
        "trial/osascript",
        "trial/shortcuts",
    ] {
        let path = window_dir().join(rel);
        let out = Command::new("sh")
            .arg("-n")
            .arg(&path)
            .output()
            .unwrap_or_else(|e| panic!("run sh -n {}: {e}", path.display()));
        assert!(
            out.status.success(),
            "sh -n {} failed: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn info_plist_lints_and_declares_tcc_keys() {
    let plist_path = window_dir().join("bundle/Info.plist");
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("plutil")
            .arg("-lint")
            .arg(&plist_path)
            .output()
            .unwrap_or_else(|e| panic!("run plutil -lint {}: {e}", plist_path.display()));
        assert!(
            out.status.success(),
            "plutil -lint {} failed: {}{}",
            plist_path.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }

    let plist = read_window_file("bundle/Info.plist");
    for required in [
        "<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>",
        "<key>NSAppleEventsUsageDescription</key><string>",
        "<key>NSCalendarsFullAccessUsageDescription</key><string>",
        "<key>NSCalendarsUsageDescription</key><string>",
        "<key>NSMicrophoneUsageDescription</key><string>",
        "<key>NSAudioCaptureUsageDescription</key><string>",
        "<key>NSSpeechRecognitionUsageDescription</key><string>",
        "<key>NSLocalNetworkUsageDescription</key><string>",
    ] {
        assert!(
            plist.contains(required),
            "window/bundle/Info.plist missing {required}"
        );
    }
}

/// What macOS calls for the Services menu is a method of the class that answers it, in the app and
/// in a trial of it, whose entry has a name of its own.
#[cfg(all(feature = "gui", target_os = "macos"))]
#[test]
fn the_services_entry_names_a_method_the_app_answers() {
    let dir = temp("services");
    let plist = dir.join("Info.plist");
    fs::copy(window_dir().join("bundle/Info.plist"), &plist).unwrap();
    let read = |key: &str| {
        let out = Command::new("plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(&plist)
            .output()
            .unwrap();
        assert!(out.status.success(), "{key}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(read("NSServices"), "1");
    let message = read("NSServices.0.NSMessage");
    assert!(native::services::Provider::answers(&message), "{message}");
    assert_eq!(read("NSServices.0.NSPortName"), read("CFBundleName"));
    let item = read("NSServices.0.NSMenuItem.default");

    let script = read_window_file("bundle.sh");
    let renames = script.lines().filter(|line| {
        line.contains("plutil -replace") && line.contains("\"$app/Contents/Info.plist\"")
    });
    for line in renames {
        let line = line.replace("$app/Contents/Info.plist", plist.to_str().unwrap());
        let done = Command::new("sh")
            .args(["-c", &line])
            .env("trial_id", "t")
            .status();
        assert!(done.unwrap().success(), "{line}");
    }
    assert_eq!(read("NSServices.0.NSPortName"), read("CFBundleName"));
    assert_ne!(read("NSServices.0.NSMenuItem.default"), item);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sign_dev_enforces_hardened_runtime() {
    let script = read_window_file("sign-dev.sh");
    assert!(
        script.contains("for program in appd agentcore native; do"),
        "sign-dev.sh should sign appd, agentcore, and native"
    );
    let codesign_lines: Vec<&str> = script
        .lines()
        .filter(|line| line.trim_start().starts_with("codesign "))
        .collect();
    assert!(
        !codesign_lines.is_empty(),
        "sign-dev.sh must sign with codesign"
    );
    for line in &codesign_lines {
        assert!(
            line.contains("--options runtime"),
            "sign-dev.sh codesign invocation must include --options runtime: {line}"
        );
    }
    // Which entitlements each program gets.
    for required in [
        "native:debug) entitlements=window/bundle/dev-debug-audio.entitlements",
        "native:*) entitlements=window/bundle/app.entitlements",
        "appd:debug) entitlements=window/bundle/dev-debug-appd.entitlements",
        "appd:*) entitlements=window/bundle/appd.entitlements",
        "*:debug) entitlements=window/bundle/dev-debug.entitlements",
    ] {
        assert!(script.contains(required), "sign-dev.sh missing {required}");
    }
    assert!(
        script.contains("window/voice-helper/build.sh")
            && codesign_lines.iter().any(|line| line
                .contains("--entitlements window/bundle/audio-input.entitlements")
                && line.contains("com.oursnever.bate.voice")),
        "sign-dev.sh must build the voice helper and sign it with audio-input"
    );

    let has = |name: &str, key: &str| {
        let ent_path = window_dir().join("bundle").join(name);
        #[cfg(target_os = "macos")]
        {
            let out = Command::new("plutil")
                .arg("-lint")
                .arg(&ent_path)
                .output()
                .unwrap_or_else(|e| panic!("run plutil -lint {}: {e}", ent_path.display()));
            assert!(
                out.status.success(),
                "plutil -lint {} failed: {}{}",
                ent_path.display(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
        }
        let ent = read_window_file(&format!("bundle/{name}"));
        assert!(
            !ent.contains("allow-dyld-environment-variables"),
            "{name} must never disable DYLD protection"
        );
        ent.contains(&format!("<key>{key}</key><true/>"))
    };
    let task = "com.apple.security.get-task-allow";
    let audio = "com.apple.security.device.audio-input";
    assert!(has("dev-debug.entitlements", task) && !has("dev-debug.entitlements", audio));
    assert!(
        has("dev-debug-audio.entitlements", task) && has("dev-debug-audio.entitlements", audio)
    );
    assert!(has("audio-input.entitlements", audio) && !has("audio-input.entitlements", task));
    // The window and the service send Apple events signed for development as in the bundle.
    let events = "com.apple.security.automation.apple-events";
    for name in ["app", "appd", "dev-debug-audio", "dev-debug-appd"] {
        assert!(has(&format!("{name}.entitlements"), events), "{name}");
    }
    // Only the window reads the calendars, and macOS refuses it without.
    let calendars = "com.apple.security.personal-information.calendars";
    for (name, reads) in [("app", true), ("dev-debug-audio", true), ("appd", false)] {
        assert_eq!(
            has(&format!("{name}.entitlements"), calendars),
            reads,
            "{name}"
        );
    }
    assert!(has("dev-debug-appd.entitlements", task));
    assert!(!has("app.entitlements", task) && !has("appd.entitlements", task));
}

#[test]
fn dev_identity_hardens_keychain_creation() {
    let script = read_window_file("dev-identity.sh");
    for required in [
        "umask 077",
        r#"mkdir -p "$(dirname "$keychain")""#,
        r#"mktemp -d "$(dirname "$keychain")/.bate-dev.XXXXXX""#,
        r#"chmod 600 "$work/new.keychain-db""#,
        "trap ",
    ] {
        assert!(
            script.contains(required),
            "window/dev-identity.sh missing {required}"
        );
    }
}

#[test]
fn bundle_script_validates_plist_cleans_temps_and_verifies_nested_code() {
    let script = read_window_file("bundle.sh");
    assert!(
        script.contains("with it a program ignores DYLD_INSERT_LIBRARIES"),
        "window/bundle.sh must state Hardened Runtime semantics accurately"
    );
    assert!(
        !script.contains("without it a program ignores"),
        "window/bundle.sh must not keep inverted Hardened Runtime comment"
    );
    assert!(
        !script.contains("--native") && !script.contains("native-trial"),
        "window/bundle.sh should build the native window directly without the old trial flag"
    );
    for required in [
        "cargo build --release --locked -p appd -p agentcore -p native",
        r#"cp "$target/release/native" "$app/Contents/MacOS/bate""#,
        r"^[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$",
        r"^[0-9]+(\.[0-9]+){0,2}$",
        r#"trap 'rm -rf -- "${tmp_icon:-}" "${tmp_zip:-}"' EXIT"#,
        r#"plutil -lint "$app/Contents/Info.plist""#,
        r#""$app/Contents/MacOS/appd""#,
        r#""$app/Contents/MacOS/agentcore""#,
        r#"cp -R recipes "$app/Contents/Resources/recipes""#,
        r#"cp -R "$target/Resources/speech" "$app/Contents/Resources/speech""#,
        r#"--entitlements window/bundle/appd.entitlements --identifier com.oursnever.bate.appd "$app/Contents/MacOS/appd""#,
        r#"--entitlements window/bundle/app.entitlements "$app""#,
        r#"window/voice-helper/build.sh "$app/Contents/MacOS/bate-voice""#,
        r#"--entitlements window/bundle/audio-input.entitlements --identifier com.oursnever.bate.voice "$app/Contents/MacOS/bate-voice""#,
        r#""$app/Contents/Helpers/Bate Helper.app""#,
        r#"codesign --verify --strict "$signed""#,
    ] {
        assert!(
            script.contains(required),
            "window/bundle.sh missing {required}"
        );
    }
}

// ---- The release gate ----

/// A made-up repository with the real `window/release.sh`, stand-ins for `gh` and for the
/// build, and a file the draft release holds. Removed when dropped.
struct Release {
    root: PathBuf,
}

const ARCHIVE: &str = "bate-v1.2.3-macos-arm64.tar.gz";

fn script(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{text}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bate-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Commits everything; gives the commit.
fn commit_all(root: &Path) -> String {
    git(root, &["add", "--all"]);
    git(root, &["commit", "-q", "-m", "made up"]);
    git(root, &["rev-parse", "HEAD"])
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Release {
    fn new(name: &str) -> Release {
        let root = temp(&format!("release-{name}"));
        fs::create_dir_all(root.join("window")).unwrap();
        fs::copy(
            window_dir().join("release.sh"),
            root.join("window/release.sh"),
        )
        .unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\nversion = \"1.2.3\"\n",
        )
        .unwrap();
        // The build: says which tier it got, and makes an app.
        script(
            &root.join("window/bundle.sh"),
            "echo \"built $BATE_SIGNING\" >> \"$(dirname \"$0\")/../calls\"\n\
             mkdir -p \"$1/Bate.app/Contents/MacOS\"\n\
             echo made > \"$1/Bate.app/Contents/MacOS/bate\"\n",
        );
        script(
            &root.join("window/smoke-bundle.sh"),
            "echo \"looked at ${1##*/}\" >> \"$(dirname \"$0\")/../calls\"\n",
        );
        fs::write(
            root.join(".gitignore"),
            "/calls\n/bin\n/draft\n/served\n/app\n/target\n/uploaded\n/key\n",
        )
        .unwrap();
        git(&root, &["init", "-q"]);
        let commit = commit_all(&root);
        // `gh`: a draft holding what is in `served/`, its state in `draft`.
        script(
            &root.join("bin/gh"),
            "root=$(dirname \"$0\")/..\n\
             echo \"gh $*\" >> \"$root/calls\"\n\
             case \"$1 $2\" in\n\
             'release view') cat \"$root/draft\"; ls \"$root/served\" ;;\n\
             'release download') while [ $# -gt 0 ]; do [ \"$1\" = --dir ] && cp \"$root\"/served/*.tar.gz \"$2\"; shift; done ;;\n\
             'release upload') cp \"$4\" \"$root/uploaded\" ;;\n\
             esac\n",
        );
        for tool in ["cargo", "npm", "codesign", "xcrun"] {
            script(
                &root.join("bin").join(tool),
                &format!("echo {tool} >> \"$(dirname \"$0\")/../calls\"\nexit 1\n"),
            );
        }
        fs::write(root.join("draft"), "true\n").unwrap();
        // The accepted archive: an app that says its commit, and whose `appd` signs a feed. The key
        // it takes updates from is in `key`.
        script(
            &root.join("app/Bate.app/Contents/MacOS/appd"),
            "[ \"$2\" = key ] && { cat \"$(dirname \"$(command -v gh)\")/../key\" 2> /dev/null; exit 0; }\n\
             echo \"feed for $3 $4 with $BATE_UPDATE_KEY, ${GH_TOKEN-no} ${GITHUB_TOKEN-no} token\"\n",
        );
        fs::write(
            root.join("app/Bate.app/Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                 <key>BateCommit</key><string>{commit}</string></dict></plist>\n"
            ),
        )
        .unwrap();
        fs::create_dir_all(root.join("served")).unwrap();
        let packed = Command::new("tar")
            .arg("-czf")
            .arg(root.join("served").join(ARCHIVE))
            .arg("-C")
            .arg(root.join("app"))
            .arg("Bate.app")
            .status()
            .unwrap();
        assert!(packed.success());
        Release { root }
    }

    /// Runs the script; whether it succeeded, and what it said.
    fn run(&self, args: &[&str], key: &str) -> (bool, String) {
        let path = format!("{}:/usr/bin:/bin", self.root.join("bin").display());
        let out = Command::new("sh")
            .arg(self.root.join("window/release.sh"))
            .args(args)
            .env("PATH", path)
            .env("BATE_UPDATE_KEY", key)
            // What the CI job has, with the right to write releases.
            .env("GH_TOKEN", "write-token")
            .env("GITHUB_TOKEN", "write-token")
            .env_remove("BATE_SIGNING")
            .env_remove("BATE_UPDATE_PUBKEY")
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }

    fn served(&self) -> String {
        self.root.join("served").join(ARCHIVE).display().to_string()
    }

    fn record(&self) -> PathBuf {
        self.root.join("docs/releases/v1.2.3.sha256")
    }

    /// Runs `publish` expecting a refusal that says `why`, with nothing published.
    fn refuses(&self, tag: &str, why: &str) {
        let (ok, said) = self.run(&["publish", tag], "");
        assert!(!ok && said.contains(why), "{why}: {said}");
        let calls = self.calls();
        assert!(!calls.contains("release edit"), "{calls}");
        assert!(!calls.contains("release upload"), "{calls}");
        assert!(!calls.contains("release create"), "{calls}");
    }
}

#[test]
fn publishing_takes_the_recorded_file_and_no_other() {
    let r = Release::new("publish");
    r.refuses("v1.2.3", "no accepted SHA-256 is recorded");

    let (ok, said) = r.run(&["record", &r.served()], "");
    assert!(ok, "{said}");
    r.refuses("v1.2.4", "the version of Cargo.toml");

    let accepted = fs::read(r.served()).unwrap();
    fs::write(r.served(), [accepted.as_slice(), b"changed"].concat()).unwrap();
    r.refuses("v1.2.3", "not the accepted file");
    // A record is not written over with what is there now.
    let (ok, said) = r.run(&["record", &r.served()], "");
    assert!(
        !ok && said.contains("already records another file"),
        "{said}"
    );
    fs::write(r.served(), &accepted).unwrap();

    fs::write(r.root.join("served/extra.zip"), "x").unwrap();
    r.refuses("v1.2.3", "extra.zip");
    fs::remove_file(r.root.join("served/extra.zip")).unwrap();
    fs::write(r.root.join("draft"), "false\n").unwrap();
    r.refuses("v1.2.3", "not a draft");
    fs::write(r.root.join("draft"), "true\n").unwrap();
    // A feed nobody can have signed now is not published.
    fs::write(r.root.join("served/feed.json"), "old").unwrap();
    r.refuses("v1.2.3", "feed.json");
    fs::remove_file(r.root.join("served/feed.json")).unwrap();

    // The record is committed after the build; a tag on another source is not published.
    commit_all(&r.root);
    fs::write(r.root.join("window/later"), "changed").unwrap();
    commit_all(&r.root);
    r.refuses("v1.2.3", "not the source of the accepted app");
    fs::remove_file(r.root.join("window/later")).unwrap();
    commit_all(&r.root);
    // An app that looks for updates is not published without its feed.
    fs::write(r.root.join("key"), "a-key\n").unwrap();
    r.refuses("v1.2.3", "BATE_UPDATE_KEY is needed");
    fs::remove_file(r.root.join("key")).unwrap();

    let (ok, said) = r.run(&["publish", "v1.2.3"], "");
    assert!(ok, "{said}");
    assert!(
        r.calls().contains("gh release edit v1.2.3 --draft=false"),
        "{}",
        r.calls()
    );
    assert!(!r.root.join("uploaded").exists());

    let (ok, said) = r.run(&["publish", "v1.2.3"], "the-key");
    assert!(ok, "{said}");
    let feed = fs::read_to_string(r.root.join("uploaded")).unwrap();
    assert!(
        feed.contains(ARCHIVE) && feed.contains("1.2.3 with the-key, no no token"),
        "{feed}"
    );

    // Nothing was built or signed again.
    let calls = r.calls();
    for tool in ["built", "cargo\n", "npm\n", "codesign\n", "xcrun\n"] {
        assert!(!calls.contains(tool), "{tool}: {calls}");
    }
}

#[test]
fn nothing_is_recorded_when_no_digest_was_made() {
    let r = Release::new("digest");
    for shasum in ["exit 1\n", "exit 0\n", "echo \"not a digest  $3\"\n"] {
        script(&r.root.join("bin/shasum"), shasum);
        let (ok, said) = r.run(&["record", &r.served()], "");
        assert!(!ok && said.contains("no SHA-256"), "{shasum:?}: {said}");
        assert!(!r.record().exists(), "{shasum:?}");
    }
}

#[test]
fn a_release_is_built_only_with_a_tier_named_and_never_over_an_archive_that_is_there() {
    let r = Release::new("build");
    for args in [&["build"][..], &["build", "release"], &["build", ""]] {
        let (ok, said) = r.run(args, "");
        assert!(
            !ok && ["adhoc", "dev", "developer-id"]
                .iter()
                .all(|t| said.contains(t)),
            "{args:?}: {said}"
        );
    }
    fs::write(r.root.join("window/new.sh"), "not committed").unwrap();
    let (ok, said) = r.run(&["build", "dev"], "");
    assert!(!ok && said.contains("window/new.sh"), "{said}");
    fs::remove_file(r.root.join("window/new.sh")).unwrap();
    assert_eq!(r.calls(), "");
    let (ok, said) = r.run(&["build", "dev"], "");
    assert!(ok, "{said}");
    assert_eq!(r.calls(), "built dev\nlooked at Bate.app\n");
    let archive = r.root.join("target/accept/v1.2.3").join(ARCHIVE);
    let first = fs::read(&archive).unwrap();
    let (ok, said) = r.run(&["build", "adhoc"], "");
    assert!(!ok && said.contains("already there"), "{said}");
    assert_eq!(fs::read(&archive).unwrap(), first);

    let (ok, said) = r.run(&["upload", archive.to_str().unwrap()], "");
    assert!(!ok && said.contains("no accepted SHA-256"), "{said}");
    assert!(!r.calls().contains("gh "), "{}", r.calls());
    let (ok, said) = r.run(&["record", archive.to_str().unwrap()], "");
    assert!(ok, "{said}");
    assert!(
        fs::read_to_string(r.record())
            .unwrap()
            .ends_with(&format!("  {ARCHIVE}\n"))
    );
    let (ok, said) = r.run(&["upload", archive.to_str().unwrap()], "");
    assert!(ok, "{said}");
    let calls = r.calls();
    assert!(
        calls.contains("gh release create v1.2.3") && calls.contains("--draft"),
        "{calls}"
    );
}

#[test]
fn the_three_signing_tiers_are_chosen_by_name_and_say_what_they_give() {
    let home = temp("tiers");
    let bin = home.join("bin");
    // The build stops at its first tool: only the choice is looked at.
    for tool in ["npm", "cargo", "codesign"] {
        script(&bin.join(tool), "echo reached the build >&2\nexit 97\n");
    }
    let run = |vars: &[(&str, &str)]| {
        let mut c = Command::new("sh");
        c.arg(window_dir().join("bundle.sh"))
            .arg(home.join("out"))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", &home)
            .env_remove("SIGN_IDENTITY")
            .env_remove("BATE_NOTARIZE_PROFILE")
            .env_remove("BATE_IMESSAGE_DB")
            .envs(vars.iter().copied());
        let out = c.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let refused = |vars: &[(&str, &str)], why: &str| {
        let (code, said) = run(vars);
        assert!(
            code == Some(2) && said.contains(why),
            "{vars:?}: {code:?} {said}"
        );
        assert!(!said.contains("reached the build"), "{said}");
    };
    let chosen = |vars: &[(&str, &str)], gives: &str| {
        let (code, said) = run(vars);
        assert!(
            code == Some(97) && said.contains(gives),
            "{vars:?}: {code:?} {said}"
        );
    };
    refused(
        &[("BATE_SIGNING", "developer")],
        "adhoc, dev or developer-id",
    );
    refused(&[("BATE_SIGNING", "dev")], "dev-identity.sh");
    refused(
        &[("BATE_SIGNING", "developer-id")],
        "Developer ID Application",
    );
    refused(
        &[("BATE_SIGNING", "adhoc"), ("BATE_NOTARIZE_PROFILE", "p")],
        "not notarised",
    );
    refused(
        &[("BATE_SIGNING", "adhoc"), ("SIGN_IDENTITY", "Somebody")],
        "SIGN_IDENTITY",
    );
    refused(
        &[("BATE_SIGNING", "adhoc"), ("BATE_TRIAL", "1")],
        "makes no release",
    );
    refused(&[("BATE_TRIAL", "1")], "needs BATE_IMESSAGE_DB");
    chosen(&[("BATE_SIGNING", "adhoc")], "no certificate");
    fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    fs::write(home.join("Library/Keychains/bate-dev.keychain-db"), "").unwrap();
    chosen(&[("BATE_SIGNING", "dev")], "self-made certificate");
    chosen(
        &[
            ("BATE_SIGNING", "developer-id"),
            (
                "SIGN_IDENTITY",
                "Developer ID Application: Made Up (AAAAAAAAAA)",
            ),
            ("BATE_NOTARIZE_PROFILE", "p"),
        ],
        "notarised by Apple",
    );
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_version_tag_only_publishes_what_was_accepted() {
    let ci = fs::read_to_string(window_dir().join("../.github/workflows/ci.yml")).unwrap();
    let job = ci.split("\n  release:\n").nth(1).unwrap();
    let job = job.split("\n  workplace:\n").next().unwrap();
    assert!(job.contains("window/release.sh publish"), "{job}");
    for builds in [
        "bundle.sh",
        "cargo",
        "npm",
        "setup-node",
        "codesign",
        "gh release",
    ] {
        assert!(!job.contains(builds), "{builds}: {job}");
    }
}
