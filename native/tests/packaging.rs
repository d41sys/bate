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
        "<key>NSMicrophoneUsageDescription</key><string>",
        "<key>NSSpeechRecognitionUsageDescription</key><string>",
        "<key>NSLocalNetworkUsageDescription</key><string>",
    ] {
        assert!(
            plist.contains(required),
            "window/bundle/Info.plist missing {required}"
        );
    }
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
        r#"trap 'rm -rf -- "${tmp_icon:-}" "${tmp_zip:-}"' EXIT INT TERM"#,
        r#"plutil -lint "$app/Contents/Info.plist""#,
        r#""$app/Contents/MacOS/appd""#,
        r#""$app/Contents/MacOS/agentcore""#,
        r#"cp -R recipes "$app/Contents/Resources/recipes""#,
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
