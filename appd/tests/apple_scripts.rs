#![cfg(target_os = "macos")]

//! Pure `/usr/bin/osascript` and `/usr/bin/osacompile` tests for the shipped AppleScript bridges.
//! Never launches or mutates Mail, Calendar, Reminders, Notes, Contacts, or Messages.

use std::fs;
use std::process::{Command, Output};

const TEXT: &str = include_str!("../src/apple/text.applescript");
const MAIL: &str = include_str!("../src/apple/mail.applescript");
const CALENDAR: &str = include_str!("../src/apple/calendar.applescript");
const REMINDERS: &str = include_str!("../src/apple/reminders.applescript");
const NOTES: &str = include_str!("../src/apple/notes.applescript");
const CONTACTS: &str = include_str!("../src/apple/contacts.applescript");
const MESSAGES: &str = include_str!("../src/apple/messages.applescript");

fn run_osascript(source: &str, argv: &[&str]) -> Output {
    Command::new("/usr/bin/osascript")
        .args(["-l", "AppleScript", "-e", source, "--"])
        .args(argv)
        .output()
        .expect("run /usr/bin/osascript")
}

#[test]
fn all_shipped_applescripts_compile_cleanly() {
    let dir = std::env::temp_dir().join(format!("appd-osacompile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let scripts: [(&str, String); 6] = [
        ("mail", format!("{TEXT}{MAIL}")),
        ("calendar", format!("{TEXT}{CALENDAR}")),
        ("reminders", format!("{TEXT}{REMINDERS}")),
        ("notes", format!("{TEXT}{NOTES}")),
        ("contacts", format!("{TEXT}{CONTACTS}")),
        ("messages", MESSAGES.to_owned()),
    ];

    for (name, source) in scripts {
        let src_path = dir.join(format!("{name}.applescript"));
        let out_path = dir.join(format!("{name}.scpt"));
        fs::write(&src_path, source).unwrap();
        let out = Command::new("/usr/bin/osacompile")
            .arg("-o")
            .arg(&out_path)
            .arg(&src_path)
            .output()
            .expect("run /usr/bin/osacompile");
        assert!(
            out.status.success(),
            "osacompile failed for {name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn row_dereferences_missing_value_and_handles_empty_lists() {
    let script = format!(
        "{TEXT}\n\
on run argv\n\
\tset r1 to my row({{}})\n\
\tset r2 to my row({{missing value}})\n\
\tset r3 to my row({{\"a\", missing value, \"b\"}})\n\
\tset r4 to my row({{42, \"x\" & tab & \"y\" & return & \"z\" & linefeed & \"w\", missing value}})\n\
\tset r5 to my row({{missing value, missing value}})\n\
\treturn (length of r1 as text) & \"|\" & r2 & \"|\" & r3 & \"|\" & r4 & \"|\" & r5\n\
end run\n"
    );
    let out = run_osascript(&script, &[]);
    assert!(
        out.status.success(),
        "osascript failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("missing value"),
        "literal missing value leaked: {stdout:?}"
    );
    assert_eq!(stdout, "1|\n|a\t\tb\n|42\tx y z w\t\n|\t\n\n");
}

#[test]
fn parse_date_accepts_valid_local_dates_and_rejects_malformed_or_tz_inputs() {
    let valid_script = format!(
        "{TEXT}\n\
on run argv\n\
\tset out to \"\"\n\
\trepeat with raw in argv\n\
\t\tset s to contents of raw\n\
\t\tset out to out & my isoDate(my parseDate(s)) & linefeed\n\
\tend repeat\n\
\treturn out\n\
end run\n"
    );
    let valid_inputs = [
        "2026-03-01",
        "2026-03-01T09:05",
        "2026-03-01T09:05:07",
        "2024-02-29T23:59:59",
        "2026-01-31",
        "2026-12-31T00:00:00",
    ];
    let out = run_osascript(&valid_script, &valid_inputs);
    assert!(
        out.status.success(),
        "valid parseDate failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got: Vec<&str> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .trim_end()
        .lines()
        .collect();
    assert_eq!(
        got,
        [
            "2026-03-01T00:00:00",
            "2026-03-01T09:05:00",
            "2026-03-01T09:05:07",
            "2024-02-29T23:59:59",
            "2026-01-31T00:00:00",
            "2026-12-31T00:00:00",
        ]
    );

    let invalid_script = format!(
        "{TEXT}\n\
on run argv\n\
\trepeat with raw in argv\n\
\t\tset s to contents of raw\n\
\t\tset failed to false\n\
\t\ttry\n\
\t\t\tmy parseDate(s)\n\
\t\ton error\n\
\t\t\tset failed to true\n\
\t\tend try\n\
\t\tif not failed then error \"expected failure for: \" & s\n\
\tend repeat\n\
\treturn \"ok\"\n\
end run\n"
    );
    let invalid_inputs = [
        "2026-03-01T25:99:99",
        "2026-03-01T24:00:00",
        "2026-03-01T09:60:00",
        "2026-03-01T09:00:60",
        "2026-03-01T09:00:00Z",
        "2026-03-01T09:00:00+02:00",
        "2026-03-01T09",
        "2026-02-30",
        "2026-02-29",
        "2026-04-31",
        "2026-13-01",
        "2026-00-01",
        "0000-01-01",
        "2026/03/01",
        "2026-03-01 09:00:00",
        "2026-03-01t09:00:00",
        "+026-03-01",
        "",
        "2026-03-01T09:00:00extra",
        "2026-03-01T09:00:00.000",
    ];
    let out = run_osascript(&invalid_script, &invalid_inputs);
    assert!(
        out.status.success(),
        "an invalid parseDate input unexpectedly succeeded: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
}

#[test]
fn mail_script_validates_action_and_recipients_before_touching_mail() {
    let script = format!("{TEXT}{MAIL}");
    let cases = [
        (["bogus", "", "", "", "", "", ""], "unknown action bogus"),
        (
            ["send", "", "", "", "", "subject", "body"],
            "needed to send",
        ),
        (
            ["send", "", "", " , \t , ", " , ", "subject", "body"],
            "needed to send",
        ),
    ];
    for (argv, expected_err) in cases {
        let out = run_osascript(&script, &argv);
        assert!(
            !out.status.success(),
            "mail({argv:?}) unexpectedly succeeded: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expected_err),
            "mail({argv:?}) stderr={stderr:?}, expected {expected_err:?}"
        );
    }
}

/// What `mail read` answers, for a message with a body of `length` characters of four bytes and
/// headers as long.
fn read_of(length: usize) -> String {
    let script = format!(
        "{TEXT}\n\
on run argv\n\
\tset long to \"\"\n\
\trepeat {length} times\n\
\t\tset long to long & \"𝄞\"\n\
\tend repeat\n\
\treturn my messageText(long, \"2026-01-01T09:00:00\", long, long)\n\
end run\n"
    );
    let out = run_osascript(&script, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_message_too_long_to_be_read_whole_says_so_first_and_fits_what_the_service_keeps() {
    let cut = read_of(15_001);
    assert!(cut.starts_with("NOT READ WHOLE: "), "{:.100}", cut);
    assert!(cut.len() <= 64 << 10, "{}", cut.len());
    let whole = read_of(15_000);
    assert!(whole.starts_with("from\t"), "{:.100}", whole);
    assert!(whole.len() <= 64 << 10, "{}", whole.len());
}
