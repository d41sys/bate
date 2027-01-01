#![cfg(target_os = "macos")]

//! Pure `/usr/bin/osascript` and `/usr/bin/osacompile` tests for the shipped AppleScript bridges.
//! Never launches or mutates Mail, Calendar, Reminders, Notes, Contacts, or Messages.
