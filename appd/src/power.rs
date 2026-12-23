//! What macOS says about the Mac's power, and the one thing the service asks of it: not to sleep
//! by itself. Only public interfaces: IOKit's power assertions and power sources, and `pmset`.
//! An assertion belongs to the process that made it, so macOS releases it when the service ends,
//! however it ends.
//!
//! A debug build with `APPD_POWER` set asks that folder instead, which is how the tests see it
//! and why no test keeps a Mac awake: `source` says `battery` or not, `pmset` is what
//! `pmset -g custom` would print, `log` gets a line for each hold and release, and `held` is
//! locked while the Mac is held.

use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
use core_foundation::string::{CFString, CFStringRef};

use crate::sys;

/// The name Activity Monitor and `pmset -g assertions` show for the hold.
pub const NAME: &str = "Bate: a bot is working or a routine is due soon";

/// `kIOPMAssertionLevelOn`.
const LEVEL_ON: u32 = 255;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: CFStringRef,
        level: u32,
        name: CFStringRef,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSGetProvidingPowerSourceType(info: CFTypeRef) -> CFStringRef;
}

/// The Mac is kept from idle sleep while this lives. The display still sleeps, and so does a
/// Mac whose lid is closed or that is told to sleep.
pub enum Hold {
    Mac(u32),
    StandIn { dir: PathBuf, _held: File },
}

fn stand_in() -> Option<PathBuf> {
    std::env::var_os("APPD_POWER")
        .filter(|_| cfg!(debug_assertions))
        .map(Into::into)
}

fn note(dir: &std::path::Path, line: &str) {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log"));
    if let Ok(mut log) = log {
        let _ = writeln!(log, "{line}");
    }
}

impl Hold {
    pub fn new() -> Result<Hold, String> {
        if let Some(dir) = stand_in() {
            let held = sys::try_lock(&dir.join("held"))
                .map_err(|e| e.to_string())?
                .ok_or("the stand-in is held by another service")?;
            note(&dir, &format!("hold {NAME}"));
            return Ok(Hold::StandIn { dir, _held: held });
        }
        let kind = CFString::from_static_string("PreventUserIdleSystemSleep");
        let name = CFString::from_static_string(NAME);
        let mut id = 0;
        // SAFETY: both strings outlive the call, and `id` has room for the answer.
        let code = unsafe {
            IOPMAssertionCreateWithName(
                kind.as_concrete_TypeRef(),
                LEVEL_ON,
                name.as_concrete_TypeRef(),
                &mut id,
            )
        };
        match code {
            0 => Ok(Hold::Mac(id)),
            _ => Err(format!("macOS refused the power assertion ({code})")),
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        match self {
            // SAFETY: the id is one `IOPMAssertionCreateWithName` gave, released once.
            Hold::Mac(id) => _ = unsafe { IOPMAssertionRelease(*id) },
            Hold::StandIn { dir, .. } => note(dir, "release"),
        }
    }
}

/// Whether the Mac draws from a battery or a UPS now. What cannot be read counts as a battery:
/// nothing is held on a guess.
pub fn on_battery() -> bool {
    if let Some(dir) = stand_in() {
        return fs::read_to_string(dir.join("source")).is_ok_and(|s| s.trim() == "battery");
    }
    // SAFETY: the call has no preconditions.
    let info = unsafe { IOPSCopyPowerSourcesInfo() };
    if info.is_null() {
        return true;
    }
    // SAFETY: `info` is the live answer of the call above.
    let kind = unsafe { IOPSGetProvidingPowerSourceType(info) };
    let battery = kind.is_null() || {
        // SAFETY: a string `info` owns, which it is read under.
        let kind = unsafe { CFString::wrap_under_get_rule(kind) };
        kind != "AC Power"
    };
    // SAFETY: `IOPSCopyPowerSourcesInfo` hands the caller the reference.
    unsafe { CFRelease(info) };
    battery
}

/// Minutes with nobody at it after which the Mac sleeps, as its settings have it: on power and
/// on battery. 0: never; `None`: not said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdleSleep {
    pub power: Option<u32>,
    pub battery: Option<u32>,
}

/// Reads `pmset -g custom`. It runs a program: never on the core thread.
pub fn idle_sleep() -> IdleSleep {
    let printed = match stand_in() {
        Some(dir) => fs::read_to_string(dir.join("pmset")).unwrap_or_default(),
        None => {
            let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
            let child = Command::new("/usr/bin/pmset")
                .args(["-g", "custom"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            drop(_spawning);
            child
                .and_then(|child| child.wait_with_output())
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                .unwrap_or_default()
        }
    };
    parse_pmset(&printed)
}

/// The Mac does not sleep by itself while its display is on, so the later of the two times
/// counts, and a display that never sleeps says nothing.
fn parse_pmset(printed: &str) -> IdleSleep {
    let mut found = IdleSleep::default();
    let (mut at, mut system, mut display) = (None, None, None);
    let mut close = |at: Option<bool>, system: Option<u32>, display: Option<u32>| {
        let minutes = match (system, display) {
            (Some(0), _) => Some(0),
            (Some(_), Some(0)) => None,
            (Some(system), display) => Some(system.max(display.unwrap_or(0))),
            (None, _) => None,
        };
        match at {
            Some(true) => found.battery = minutes,
            Some(false) => found.power = minutes,
            // Another source, such as a UPS.
            None => {}
        }
    };
    for line in printed.lines() {
        if !line.starts_with(char::is_whitespace) {
            close(at, system.take(), display.take());
            at = match line.trim_end() {
                "Battery Power:" => Some(true),
                "AC Power:" => Some(false),
                _ => None,
            };
        }
        let mut words = line.split_whitespace();
        let into = match words.next() {
            Some("sleep") => &mut system,
            Some("displaysleep") => &mut display,
            _ => continue,
        };
        *into = words.next().and_then(|m| m.parse().ok());
    }
    close(at, system, display);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sleep_time_of_each_source_is_read_and_the_display_and_disk_times_are_not() {
        let printed = "Battery Power:\n disksleep 10\n sleep                1\n displaysleep 2\nAC Power:\n sleep 0\nUPS Power:\n sleep 5\n";
        assert_eq!(
            parse_pmset(printed),
            IdleSleep {
                power: Some(0),
                battery: Some(2)
            }
        );
        // A desktop Mac names no battery.
        assert_eq!(parse_pmset("AC Power:\n sleep 10\n").battery, None);
    }
}
