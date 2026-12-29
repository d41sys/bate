//! Every `appd` a test starts is built here, with stand-ins for what reaches the owner's apps:
//! `osascript` (Mail, Calendar, Notes, Messages), `shortcuts`, `open`, the iMessage send command
//! and database, the Trash, the clock and the Mac's power. A test that forgets its own fails; it never reaches the real one.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const APPD: &str = env!("CARGO_BIN_EXE_appd");

/// What a test gets when it brought no stand-in of its own: a note of the call, and a failure.
const REFUSE: &str = "#!/bin/sh\necho \"$0 $*\" >> \"$(dirname \"$0\")/reached.log\"\necho 'this test has no stand-in of its own: the real app is never asked' >&2\nexit 1\n";

/// The programs replaced, by the variable a debug build of `appd` takes each from.
pub const PROGRAMS: [(&str, &str); 4] = [
    ("BATE_OSASCRIPT", "osascript"),
    ("BATE_SHORTCUTS", "shortcuts"),
    ("BATE_IMESSAGE_SEND_CMD", "imessage-send"),
    ("APPD_OPEN", "open"),
];

/// `appd`, its stand-ins kept under `dir`. A test's own `env` call replaces one.
pub fn appd(dir: &Path) -> Command {
    appd_at(APPD, dir)
}

/// As [`appd`], for `program`: a copy of it.
pub fn appd_at(program: impl AsRef<OsStr>, dir: &Path) -> Command {
    // A release build ignores the overrides and would ask the real apps.
    const { assert!(cfg!(debug_assertions), "tests start a debug appd only") };
    let own = dir.join("stand-ins");
    fs::create_dir_all(own.join("Trash")).unwrap();
    let mut command = Command::new(program);
    for (variable, name) in PROGRAMS {
        let path = own.join(name);
        if !path.exists() {
            fs::write(&path, REFUSE).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        command.env(variable, path);
    }
    command.env("APPD_TRASH", own.join("Trash"));
    // The clock and the Mac's power are the test's: it moves time by writing `clock`, says what
    // the Mac runs on in `power/`, and no test keeps the owner's Mac awake.
    fs::create_dir_all(own.join("power")).unwrap();
    command.env("APPD_CLOCK", own.join("clock"));
    command.env("APPD_POWER", own.join("power"));
    // No database is there: the owner's Messages are not read.
    command.env("BATE_IMESSAGE_DB", own.join("chat.db"));
    command
}

/// Fails the test whose service asked a stand-in that only refuses.
pub fn assert_unreached(dir: &Path) {
    let reached = fs::read_to_string(dir.join("stand-ins/reached.log")).unwrap_or_default();
    assert!(
        reached.is_empty() || std::thread::panicking(),
        "a test without a stand-in of its own reached for the owner's apps:\n{reached}"
    );
}
