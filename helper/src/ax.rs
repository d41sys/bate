//! What the helper does in other apps: lists their windows, reads a window's accessibility
//! tree, acts on its elements, posts keys, chords, menu actions, scrolls and clicks, takes a
//! picture of one window, and builds bounded active-window context snapshots. Every capture and
//! control surface enforces the sensitive-app and banking denylist fail-closed. Most calls talk to
//! macOS and need the user's permission; the pure helpers (mapping, chunking, matching and bounds,
//! `find_target`, `apps_text`, `windows_list`, `screencapture_args`, `validate_png_bytes`) and the
//! private capture temp file guard are unit-tested directly.

use crate::area::Area;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::array::{
    CFArrayCreate, CFArrayGetCount, CFArrayGetTypeID, CFArrayGetValueAtIndex,
};
use core_foundation_sys::base::{CFGetTypeID, CFIndex, CFRange, CFRelease, CFTypeID};
use core_foundation_sys::data::{
    CFDataCreateMutable, CFDataGetBytePtr, CFDataGetLength, CFMutableDataRef,
};
use core_foundation_sys::dictionary::CFDictionaryGetValue;
use core_foundation_sys::string::CFStringGetCharacters;
use proto::desktop::{
    ActiveContext, Denylist, LOOK_AGAIN, MAX_CONTEXT_BYTES, MAX_TREE_BYTES, MAYBE_PUT_IN, Modifier,
    NO_CURSOR_IN_TIME, Permissions, SENSITIVE_APP_ERROR, TRUNCATED_MARKER, pid_exe,
    truncate_utf8_bytes,
};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString, c_void};
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Most elements one `look` lists; the rest of a big window is cut.
const MAX_ELEMENTS: usize = 500;
const MAX_DEPTH: usize = 30;
/// A window of an app that does not answer is read for this long at most.
const READ_TIME: Duration = Duration::from_secs(10);
/// Longest label or value shown for one element.
const MAX_LABEL: usize = 200;
/// Maximum Unicode scalar values sent before pausing briefly so apps do not drop input.
const TYPE_CHUNK_CHARS: usize = 16;
/// Pause between typed chunks so macOS apps drain synthetic key events cleanly.
const TYPE_CHUNK_PAUSE: Duration = Duration::from_millis(8);

const K_AX_VALUE_CGPOINT: u32 = 1;
const K_AX_VALUE_CGSIZE: u32 = 2;
const K_AX_VALUE_CFRANGE: u32 = 4;
const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_SCROLL_EVENT_UNIT_PIXEL: u32 = 0;
const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;
const K_CG_EVENT_FLAG_SHIFT: u64 = 1 << 17;
const K_CG_EVENT_FLAG_CONTROL: u64 = 1 << 18;
const K_CG_EVENT_FLAG_OPTION: u64 = 1 << 19;
const K_CG_EVENT_FLAG_COMMAND: u64 = 1 << 20;
/// Absolute path to macOS's built-in capture tool (avoids `PATH` lookup).
const SCREENCAPTURE_PATH: &str = "/usr/sbin/screencapture";
/// 8-byte PNG file signature.
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// Maximum stderr bytes kept from `screencapture` on failure.
const MAX_STDERR_BYTES: usize = 4096;
/// Darwin `<sys/fcntl.h>` `O_NOFOLLOW`: refuse symlinks when creating or reading temp files.
const O_NOFOLLOW: i32 = 0x0100;

/// Bate's bundle identifier; the helper's, the dictation helper's and a variant's start with it.
const BATE_ID: &str = "com.oursnever.bate";
/// What an action aimed at Bate is told.
pub const BATE_WINDOW_ERROR: &str =
    "Bate's own windows cannot be used: the desktop tool never acts on Bate.";

type Raw = *const c_void;

/// Owns a CoreFoundation / CoreGraphics object created under the create rule and releases it on drop.
struct OwnedCf(Raw);

impl OwnedCf {
    fn new(raw: Raw) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    fn as_ptr(&self) -> Raw {
        self.0
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null CF object owned under the create rule.
        unsafe { CFRelease(self.0) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Raw) -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Raw;
    fn AXUIElementCreateSystemWide() -> Raw;
    fn AXUIElementGetPid(element: Raw, pid: *mut i32) -> i32;
    fn AXUIElementCopyElementAtPosition(app: Raw, x: f32, y: f32, element: *mut Raw) -> i32;
    fn AXUIElementCopyAttributeValue(element: Raw, attribute: Raw, value: *mut Raw) -> i32;
    fn AXUIElementSetAttributeValue(element: Raw, attribute: Raw, value: Raw) -> i32;
    fn AXUIElementIsAttributeSettable(element: Raw, attribute: Raw, settable: *mut u8) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: Raw,
        attribute: Raw,
        parameter: Raw,
        value: *mut Raw,
    ) -> i32;
    fn AXUIElementPerformAction(element: Raw, action: Raw) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Raw, seconds: f32) -> i32;
    fn AXValueCreate(value_type: u32, value_ptr: *const c_void) -> Raw;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: Raw, value_type: u32, value_ptr: *mut c_void) -> bool;
    // Not documented, but what every tool that matches an AX window to a window id uses.
    fn _AXUIElementGetWindow(element: Raw, window: *mut u32) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Raw;
    fn CGWindowListCreateImage(bounds: CGRect, option: u32, window: u32, image: u32) -> Raw;
    fn CGWindowListCreateImageFromArray(bounds: CGRect, windows: Raw, option: u32) -> Raw;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGEventCreateKeyboardEvent(source: Raw, key: u16, down: bool) -> Raw;
    fn CGEventKeyboardSetUnicodeString(event: Raw, length: usize, text: *const u16);
    fn CGEventSetFlags(event: Raw, flags: u64);
    fn CGEventCreateScrollWheelEvent2(
        source: Raw,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> Raw;
    fn CGEventCreateMouseEvent(source: Raw, mouse_type: u32, position: CGPoint, button: u32)
    -> Raw;
    fn CGEventSetIntegerValueField(event: Raw, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: Raw);
    fn CGEventPostToPid(pid: i32, event: Raw);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Raw,
        buffer: *const u8,
        buf_len: isize,
        is_directory: bool,
    ) -> Raw;
    fn CFBundleCopyInfoDictionaryForURL(url: Raw) -> Raw;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageDestinationCreateWithData(
        data: CFMutableDataRef,
        kind: Raw,
        count: usize,
        options: Raw,
    ) -> Raw;
    fn CGImageDestinationAddImage(destination: Raw, image: Raw, properties: Raw);
    fn CGImageDestinationFinalize(destination: Raw) -> bool;
}

/// Whether the helper may use the accessibility API: the permission to read and control apps.
pub fn trusted() -> bool {
    // SAFETY: no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// Whether the helper may take pictures of other apps' windows.
pub fn can_capture() -> bool {
    // SAFETY: no arguments.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Makes macOS list the helper under Accessibility and asks the user, where it lacks it. Once in a
/// run of the helper: macOS asks once, and a refusal is not asked again at every call.
pub fn ask_accessibility() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if !trusted() {
            let key = CFString::new("AXTrustedCheckOptionPrompt");
            let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
            // SAFETY: a valid dictionary for the call.
            unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef() as Raw) };
        }
    });
}

/// The same for Screen Recording.
pub fn ask_screen_recording() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if !can_capture() {
            // SAFETY: no arguments.
            unsafe { CGRequestScreenCaptureAccess() };
        }
    });
}

/// A window on screen.
#[derive(Clone, Debug)]
pub struct Win {
    pub id: u32,
    pub pid: i32,
    pub owner: String,
    pub bundle_id: Option<String>,
    /// The process's program file, if it can be told.
    pub exe: Option<PathBuf>,
    pub title: String,
    pub width: i64,
    pub height: i64,
    /// `kCGWindowLayer`: 0 for an app's own windows, higher for panels, menus and overlays.
    pub layer: i64,
    /// Top-left corner on the screen, in the coordinates mouse events use.
    pub x: f64,
    pub y: f64,
}

/// Resolves the macOS bundle identifier (`CFBundleIdentifier`) for the `.app` bundle containing
/// `exe`, if `exe` lives inside an `.app` bundle.
pub fn bundle_id_for_exe(exe: &Path) -> Option<String> {
    let app_dir = exe
        .ancestors()
        .find(|p| p.extension() == Some(OsStr::new("app")))?;
    let bytes = app_dir.as_os_str().as_bytes();
    if bytes.is_empty() {
        return None;
    }
    // SAFETY: `bytes` points to valid memory for its length; returned CFURL is ours (create rule).
    let url = unsafe {
        CFURLCreateFromFileSystemRepresentation(null(), bytes.as_ptr(), bytes.len() as isize, true)
    };
    if url.is_null() {
        return None;
    }
    // SAFETY: `url` is a valid CFURL we own and release via `CFType`.
    let url = unsafe { CFType::wrap_under_create_rule(url as CFTypeRef) };
    // SAFETY: `url` is a valid CFURL; returned CFDictionary is ours (create rule).
    let info = unsafe { CFBundleCopyInfoDictionaryForURL(url.as_CFTypeRef()) };
    if info.is_null() {
        return None;
    }
    // SAFETY: `info` is a valid CFDictionary we own and release via `CFType`.
    let info = unsafe { CFType::wrap_under_create_rule(info as CFTypeRef) };
    string(get(info.as_CFTypeRef(), "CFBundleIdentifier"))
}

/// A process's program file and the bundle identifier of the app around it.
type Program = (Option<PathBuf>, Option<String>);

fn program(pid: i32, cache: &mut HashMap<i32, Program>) -> Program {
    cache
        .entry(pid)
        .or_insert_with(|| {
            let exe = pid_exe(pid);
            let bundle = exe.as_deref().and_then(bundle_id_for_exe);
            (exe, bundle)
        })
        .clone()
}

/// Whether `name` is exactly, in any case, a program or window owner of Bate's.
fn is_bate_name(name: &str) -> bool {
    ["bate", "bate helper", "bate-helper", "bate-voice"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

/// Whether a process is Bate's (the app with its Quick Ask panel, or a helper), whatever its
/// copy is called: by its pid, the owner of its window, its bundle identifier or its program.
/// An unbundled build's window program is `native`, beside the service it was built with.
fn is_bate(pid: i32, owner: &str, bundle_id: Option<&str>, exe: Option<&Path>) -> bool {
    u32::try_from(pid).is_ok_and(|pid| pid == std::process::id())
        || is_bate_name(owner)
        || bundle_id.is_some_and(|id| {
            id.to_ascii_lowercase()
                .strip_prefix(BATE_ID)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-']))
        })
        || exe.is_some_and(|exe| {
            exe.file_name().and_then(OsStr::to_str).is_some_and(|name| {
                is_bate_name(name) || (name == "native" && exe.with_file_name("appd").is_file())
            })
        })
}

impl Win {
    fn is_bate(&self) -> bool {
        is_bate(
            self.pid,
            &self.owner,
            self.bundle_id.as_deref(),
            self.exe.as_deref(),
        )
    }
}

/// Refuses fail-closed if `win` is Bate's, or belongs to a protected app, bundle ID, or sensitive
/// window title.
pub fn check_window_allowed(win: &Win, denylist: &Denylist) -> Result<(), String> {
    if win.is_bate() {
        return Err(BATE_WINDOW_ERROR.into());
    }
    if denylist.is_sensitive_app(&win.owner, win.bundle_id.as_deref(), Some(&win.title)) {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    Ok(())
}

/// Refuses fail-closed if any visible non-Bate window on screen matches the denylist.
pub fn check_screen_allowed(wins: &[Win], denylist: &Denylist) -> Result<(), String> {
    for win in wins {
        if win.is_bate() {
            continue;
        }
        check_window_allowed(win, denylist)?;
    }
    Ok(())
}

/// Filters Bate's and all denylisted windows out of `wins`.
pub fn filter_windows(wins: Vec<Win>, denylist: &Denylist) -> Vec<Win> {
    wins.into_iter()
        .filter(|w| check_window_allowed(w, denylist).is_ok())
        .collect()
}

fn get(dict: Raw, key: &str) -> Option<CFType> {
    let key = CFString::new(key);
    // SAFETY: `dict` is a CFDictionary that outlives the call; the key is a CFString.
    let value = unsafe { CFDictionaryGetValue(dict.cast(), key.as_concrete_TypeRef().cast()) };
    // SAFETY: a value of a dictionary is valid while the dictionary is; this takes its own hold.
    (!value.is_null()).then(|| unsafe { CFType::wrap_under_get_rule(value) })
}

fn int(value: Option<CFType>) -> Option<i64> {
    value?.downcast::<CFNumber>()?.to_i64()
}

/// A size or position: macOS gives fractional ones on scaled displays.
fn float(value: Option<CFType>) -> Option<f64> {
    value?.downcast::<CFNumber>()?.to_f64()
}

fn string(value: Option<CFType>) -> Option<String> {
    Some(value?.downcast::<CFString>()?.to_string())
}

/// All layer-0 windows on screen, front to back, before denylist filtering.
/// shortcut: a minimised window or one on another Space is not listed, nor is an app that has
/// none; add them when a bot needs to reach those.
pub fn raw_windows() -> Vec<Win> {
    let mut wins = every_layer();
    // Layer 0 is where an app's own windows are: menus, the Dock and overlays are not.
    wins.retain(|w| w.layer == 0);
    wins
}

/// The windows on screen at every layer, front to back.
fn every_layer() -> Vec<Win> {
    // On screen only (1), without the desktop's own elements (16).
    // SAFETY: plain call; the list is ours to release, which the wrapper does.
    let list = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) };
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: the copy is ours (create rule).
    let list = unsafe { CFType::wrap_under_create_rule(list as CFTypeRef) };
    // SAFETY: `list` is a CFArray, which that call returns.
    let count = unsafe { CFArrayGetCount(list.as_CFTypeRef().cast()) };
    let mut wins = Vec::new();
    let mut programs = HashMap::new();
    for i in 0..count {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        let Some(layer) = int(get(entry, "kCGWindowLayer")) else {
            continue;
        };
        let Some(bounds) = get(entry, "kCGWindowBounds") else {
            continue;
        };
        let float_of = |key| float(get(bounds.as_CFTypeRef(), key)).unwrap_or(0.0);
        let size = |key| float_of(key).round() as i64;
        let (width, height) = (size("Width"), size("Height"));
        let (Some(id), Some(pid), Some(owner)) = (
            int(get(entry, "kCGWindowNumber")),
            int(get(entry, "kCGWindowOwnerPID")),
            string(get(entry, "kCGWindowOwnerName")),
        ) else {
            continue;
        };
        if width < 2 || height < 2 {
            continue;
        }
        let pid = pid as i32;
        let (exe, bundle_id) = program(pid, &mut programs);
        wins.push(Win {
            id: id as u32,
            pid,
            owner,
            bundle_id,
            exe,
            // Without Screen Recording macOS leaves the title out.
            title: string(get(entry, "kCGWindowName")).unwrap_or_default(),
            width,
            height,
            layer,
            x: float_of("X"),
            y: float_of("Y"),
        });
    }
    wins
}

/// The non-sensitive windows on screen, front to back. Denylisted windows are always filtered out.
pub fn windows(denylist: &Denylist) -> Vec<Win> {
    filter_windows(raw_windows(), denylist)
}

/// The apps and their windows, as the bot reads them. Bate's and denylisted windows are always
/// omitted.
pub fn apps_text(wins: &[Win], denylist: &Denylist) -> String {
    let visible: Vec<&Win> = wins
        .iter()
        .filter(|w| check_window_allowed(w, denylist).is_ok())
        .collect();
    if visible.is_empty() {
        return "No app has a window on screen.".into();
    }
    let mut owners: Vec<&str> = Vec::new();
    for w in &visible {
        if !owners.contains(&w.owner.as_str()) {
            owners.push(&w.owner);
        }
    }
    let mut out = String::new();
    for owner in owners {
        out.push_str(&format!("{}\n", clip(owner)));
        for w in visible.iter().filter(|w| w.owner == owner) {
            out.push_str(&format!(
                "  window {} \"{}\" {}x{}\n",
                w.id,
                clip(&w.title),
                w.width,
                w.height
            ));
        }
    }
    out
}

/// The window the bot means: the app's `window`, or its front one. Refuses fail-closed if the
/// requested app or matched window is Bate or on the denylist.
pub fn find_target<'a>(
    raw_wins: &'a [Win],
    app: &str,
    window: Option<u32>,
    denylist: &Denylist,
) -> Result<&'a Win, String> {
    let app = app.trim();
    if is_bate_name(app) {
        return Err(BATE_WINDOW_ERROR.into());
    }
    if denylist.is_sensitive_app(app, None, None) {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    let of_app: Vec<&Win> = raw_wins
        .iter()
        .filter(|w| w.owner.to_lowercase() == app.to_lowercase())
        .collect();
    let Some(front) = of_app.first() else {
        let mut seen = HashSet::new();
        let owners: Vec<&str> = raw_wins
            .iter()
            .filter(|w| check_window_allowed(w, denylist).is_ok())
            .map(|w| w.owner.as_str())
            .filter(|o| seen.insert(*o))
            .collect();
        return Err(format!(
            "No app named {app} has a window on screen. Apps that have: {}.",
            owners.join(", ")
        ));
    };
    let chosen = match window {
        None => *front,
        Some(id) => of_app.iter().find(|w| w.id == id).copied().ok_or_else(|| {
            let ids: Vec<String> = of_app
                .iter()
                .filter(|w| check_window_allowed(w, denylist).is_ok())
                .map(|w| w.id.to_string())
                .collect();
            format!("{app} has no window {id}; its windows: {}.", ids.join(", "))
        })?,
    };
    check_window_allowed(chosen, denylist)?;
    Ok(chosen)
}

/// One line of text: no line breaks, and cut at `MAX_LABEL`.
fn clip(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_LABEL)
        .collect()
}

fn attr(element: &CFType, name: &str) -> Option<CFType> {
    let name = CFString::new(name);
    let mut value: Raw = null();
    // SAFETY: valid element and name; `value` is set only on success.
    let error = unsafe {
        AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            name.as_concrete_TypeRef().cast(),
            &mut value,
        )
    };
    // SAFETY: a copied attribute is ours (create rule).
    (error == 0 && !value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) })
}

/// What an attribute holds, as text: a string, a number or a yes/no.
fn text(element: &CFType, name: &str) -> Option<String> {
    let value = attr(element, name)?;
    if let Some(s) = value.downcast::<CFString>() {
        return Some(s.to_string());
    }
    if let Some(n) = value.downcast::<CFNumber>() {
        return n
            .to_i64()
            .map(|n| n.to_string())
            .or(n.to_f64().map(|f| f.to_string()));
    }
    value
        .downcast::<CFBoolean>()
        .map(|b| bool::from(b).to_string())
}

fn children(element: &CFType, name: &str) -> Vec<CFType> {
    let Some(list) = attr(element, name) else {
        return Vec::new();
    };
    let list = list.as_CFTypeRef();
    // SAFETY: valid object; the type is checked before it is read as an array.
    if unsafe { CFGetTypeID(list) != CFArrayGetTypeID() } {
        return Vec::new();
    }
    // SAFETY: `list` is a CFArray; the indexes are in range; each entry gets its own hold.
    unsafe {
        (0..CFArrayGetCount(list.cast()))
            .map(|i| CFType::wrap_under_get_rule(CFArrayGetValueAtIndex(list.cast(), i)))
            .collect()
    }
}

/// `kAXErrorCannotComplete`: an app that did not answer in time.
const CANNOT_COMPLETE: i32 = -25204;

fn why(error: i32) -> String {
    match error {
        -25211 => "Accessibility is not allowed for Bate Helper.".into(),
        -25202 | -25201 => "The element is gone: look again.".into(),
        CANNOT_COMPLETE => "The app did not answer.".into(),
        -25205 => "The element has no such attribute.".into(),
        -25206 => "The element cannot do that.".into(),
        n => format!("macOS refused (accessibility error {n})."),
    }
}

/// The latest `look`, under a number of its own. A `look` whose answer never came, or that was
/// another bot's, renumbers the elements too: an action says which one its number is from.
pub struct Readings {
    number: u64,
    tree: Option<Tree>,
    /// The latest field that text may be put into, under a number of its own: Quick Ask takes no
    /// bot's reading away.
    field: (u64, Option<Kept>),
}

impl Readings {
    /// Counts on from the time, so that a number from a helper that ran before is never one of
    /// this one's.
    pub fn start() -> Readings {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let number = now.map_or(0, |d| d.as_millis() as u64);
        Readings {
            number,
            tree: None,
            field: (number, None),
        }
    }

    pub fn keep_field(&mut self, field: Option<Kept>) {
        self.field = (self.field.0 + 1, field);
    }

    /// The number of the field that text may be put into now.
    pub fn latest_field(&self) -> Option<u64> {
        self.field.1.as_ref().map(|_| self.field.0)
    }

    /// The field that had `number`, if none was read since.
    pub fn field(&self, number: Option<u64>) -> Result<&Kept, String> {
        (self.field.1.as_ref())
            .filter(|_| number == Some(self.field.0))
            .ok_or_else(|| "The selected text was read again since: nothing was changed.".into())
    }

    pub fn keep(&mut self, tree: Tree) {
        self.number += 1;
        self.tree = Some(tree);
    }

    /// The number of the latest reading.
    pub fn latest(&self) -> u64 {
        self.number
    }

    /// The elements an action in `win` that was shown `reading` may name: only the latest
    /// reading's, and only if it was of this window.
    pub fn tree(&self, reading: Option<u64>, win: &Win) -> Result<&Tree, String> {
        self.tree
            .as_ref()
            .filter(|t| reading == Some(self.number) && t.pid == win.pid && t.window == win.id)
            .ok_or_else(|| LOOK_AGAIN.into())
    }
}

/// A window's elements as the last `look` numbered them, until the next one.
pub struct Tree {
    pub pid: i32,
    pub window: u32,
    pub owner: String,
    pub bundle_id: Option<String>,
    pub title: String,
    elements: Vec<CFType>,
}

impl Tree {
    fn element(&self, number: u32) -> Result<&CFType, String> {
        number
            .checked_sub(1)
            .and_then(|i| self.elements.get(i as usize))
            .ok_or_else(|| format!("There is no element {number} in the window: look again."))
    }

    fn check_allowed(&self, denylist: &Denylist) -> Result<(), String> {
        if denylist.is_sensitive_app(&self.owner, self.bundle_id.as_deref(), Some(&self.title)) {
            return Err(SENSITIVE_APP_ERROR.into());
        }
        Ok(())
    }

    fn live_title(&self) -> Option<String> {
        self.elements
            .first()
            .and_then(|root| text(root, "AXTitle"))
            .filter(|t| !t.is_empty())
            .or_else(|| live_window_title(self.pid, self.window))
    }

    fn check_allowed_with_live_title<F>(
        &self,
        denylist: &Denylist,
        live_title: F,
    ) -> Result<(), String>
    where
        F: FnOnce() -> Option<String>,
    {
        self.check_allowed(denylist)?;
        check_live_title_allowed(
            &self.owner,
            self.bundle_id.as_deref(),
            live_title().as_deref(),
            denylist,
        )
    }
}

/// Refuses fail-closed if a freshly queried live `AXTitle` matches the denylist.
fn check_live_title_allowed(
    owner: &str,
    bundle_id: Option<&str>,
    live_title: Option<&str>,
    denylist: &Denylist,
) -> Result<(), String> {
    if let Some(title) = live_title
        && !title.is_empty()
        && denylist.is_sensitive_app(owner, bundle_id, Some(title))
    {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    Ok(())
}

fn app_element(pid: i32) -> CFType {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 5.0) };
    app
}

fn find_window_element(pid: i32, window_id: u32, timeout_secs: f32) -> Option<CFType> {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), timeout_secs) };
    for window in children(&app, "AXWindows") {
        let mut id = 0u32;
        // SAFETY: valid element and out-pointer.
        let error = unsafe { _AXUIElementGetWindow(window.as_CFTypeRef(), &mut id) };
        if error == 0 && id == window_id {
            // SAFETY: valid element.
            unsafe { AXUIElementSetMessagingTimeout(window.as_CFTypeRef(), timeout_secs) };
            return Some(window);
        }
    }
    None
}

fn focus_window(win: &Win) -> Result<CFType, String> {
    let app = app_element(win.pid);
    let window = window_element(win)?;
    let _ = set(&app, "AXFrontmost", &CFBoolean::true_value().as_CFType());
    let _ = set(&window, "AXMain", &CFBoolean::true_value().as_CFType());
    let raise = CFString::new("AXRaise");
    // SAFETY: valid element and action name.
    unsafe {
        AXUIElementPerformAction(window.as_CFTypeRef(), raise.as_concrete_TypeRef().cast());
    }
    Ok(window)
}

/// Waits up to a second for `ready`: focusing lands only once the window server caught up.
/// False when it did not, so nothing is sent to whatever is in front instead. By the clock: an app
/// that hangs makes each look take seconds.
fn settled(ready: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(1);
    loop {
        if ready() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The window an event at `point` lands on: the frontmost of `wins` (front to back) holding it.
fn window_at(wins: &[Win], point: CGPoint) -> Option<u32> {
    wins.iter().find(|w| holds(w, point)).map(|w| w.id)
}

fn holds(w: &Win, point: CGPoint) -> bool {
    (w.x..w.x + w.width as f64).contains(&point.x)
        && (w.y..w.y + w.height as f64).contains(&point.y)
}

/// The process that draws notifications.
const NOTIFICATIONS_ID: &str = "com.apple.notificationcenterui";

/// Refuses `point` if something else of Bate's may lie there in front of `target`: a window, or
/// a notification, whose buttons answer Bate's question. `wins` are the windows at every layer,
/// front to back: Quick Ask's panel floats over other apps. While a notification shows, its
/// window is as large as the screen, so `owner_at` says whose the point is; not known, it is
/// refused. An app may draw a page in a process of its own, so any other owner will do.
fn free_of_bate(
    wins: &[Win],
    target: &Win,
    point: CGPoint,
    owner_at: impl Fn(CGPoint) -> Option<i32>,
) -> Result<(), String> {
    let mut over = (wins.iter().take_while(|w| w.id != target.id)).filter(|w| holds(w, point));
    if over.clone().any(Win::is_bate) {
        return Err(BATE_WINDOW_ERROR.into());
    }
    let banner = over.find(|w| w.bundle_id.as_deref() == Some(NOTIFICATIONS_ID));
    if banner.is_some_and(|b| owner_at(point).is_none_or(|pid| pid == b.pid)) {
        return Err(
            "A notification lies at that point; nothing was sent. Try again once it is gone."
                .into(),
        );
    }
    Ok(())
}

/// The process whose element is on top at `point`, as the accessibility API finds it.
fn pid_at(point: CGPoint) -> Option<i32> {
    // SAFETY: the created element is ours to release, which the wrapper does.
    let system = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateSystemWide()) };
    let mut found: Raw = null();
    // SAFETY: `system` is alive and `found` takes one element.
    let status = unsafe {
        AXUIElementCopyElementAtPosition(
            system.as_CFTypeRef(),
            point.x as f32,
            point.y as f32,
            &mut found,
        )
    };
    if status != 0 || found.is_null() {
        return None;
    }
    // SAFETY: the copy is ours (create rule) and is not null.
    let element = unsafe { CFType::wrap_under_create_rule(found as CFTypeRef) };
    let mut pid = 0;
    // SAFETY: `element` is alive and `pid` takes one number.
    (unsafe { AXUIElementGetPid(element.as_CFTypeRef(), &mut pid) } == 0).then_some(pid)
}

/// Refuses unless `win` is what an event at `point` reaches.
fn reaches(win: &Win, point: CGPoint) -> Result<(), String> {
    let front = settled(|| window_at(&raw_windows(), point) == Some(win.id));
    // Looked at last, just before the events are posted.
    free_of_bate(&every_layer(), win, point, pid_at)?;
    if front {
        return Ok(());
    }
    Err(format!(
        "Window {} of {} did not come to the front, or another window covers it; nothing was sent.",
        win.id, win.owner
    ))
}

/// The layer of the Dock (`kCGDockWindowLevel`). From it up are the Dock, the menu bar, status
/// items, pop-up menus and screen overlays: drawn over every window, and often over the whole
/// screen without taking a key.
const DOCK_LAYER: i64 = 20;

fn overlaps(a: &Win, b: &Win) -> bool {
    a.x < b.x + b.width as f64
        && b.x < a.x + a.width as f64
        && a.y < b.y + b.height as f64
        && b.y < a.y + a.height as f64
}

/// Whether keys sent to `target`'s app land in `target`. `wins` are the windows at every layer,
/// front to back; `focused` is the app that has the keyboard focus. The app must have it, no
/// window may be in front of `target` at its layer, and no panel of another app (a prompt, a
/// floating window) may cover it. A window from the Dock's layer up does not count: one of those
/// that takes keys takes the focus too.
fn keys_reach(wins: &[Win], focused: Option<i32>, target: &Win) -> bool {
    if focused != Some(target.pid) {
        return false;
    }
    let Some(at) = wins.iter().position(|w| w.id == target.id) else {
        return false;
    };
    wins[..at].iter().all(|w| match w.layer {
        0 => false,
        1..DOCK_LAYER => w.pid == target.pid || !overlaps(w, target),
        _ => true,
    })
}

/// The process of the app that has the keyboard focus.
fn focused_pid() -> Option<i32> {
    // SAFETY: plain call; the system-wide element is ours (create rule).
    let system = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateSystemWide()) };
    let app = attr(&system, "AXFocusedApplication")?;
    let mut pid = 0;
    // SAFETY: valid element and out-pointer.
    (unsafe { AXUIElementGetPid(app.as_CFTypeRef(), &mut pid) } == 0).then_some(pid)
}

fn ax_point(element: &CFType, name: &str) -> Option<CGPoint> {
    let value = attr(element, name)?;
    // SAFETY: verify CFTypeID is AXValue before unpacking.
    if unsafe { CFGetTypeID(value.as_CFTypeRef()) != AXValueGetTypeID() } {
        return None;
    }
    let mut point = CGPoint { x: 0.0, y: 0.0 };
    // SAFETY: `value` is a valid AXValue and `point` matches `kAXValueTypeCGPoint`.
    let ok = unsafe {
        AXValueGetValue(
            value.as_CFTypeRef(),
            K_AX_VALUE_CGPOINT,
            (&raw mut point).cast(),
        )
    };
    ok.then_some(point)
}

fn ax_size(element: &CFType, name: &str) -> Option<CGSize> {
    let value = attr(element, name)?;
    // SAFETY: verify CFTypeID is AXValue before unpacking.
    if unsafe { CFGetTypeID(value.as_CFTypeRef()) != AXValueGetTypeID() } {
        return None;
    }
    let mut size = CGSize {
        width: 0.0,
        height: 0.0,
    };
    // SAFETY: `value` is a valid AXValue and `size` matches `kAXValueTypeCGSize`.
    let ok = unsafe {
        AXValueGetValue(
            value.as_CFTypeRef(),
            K_AX_VALUE_CGSIZE,
            (&raw mut size).cast(),
        )
    };
    ok.then_some(size)
}

/// Where a piece of text starts and how long it is.
fn ax_range(element: &CFType, name: &str) -> Option<(isize, isize)> {
    let value = attr(element, name)?;
    // SAFETY: verify CFTypeID is AXValue before unpacking.
    if unsafe { CFGetTypeID(value.as_CFTypeRef()) != AXValueGetTypeID() } {
        return None;
    }
    let mut range: [isize; 2] = [0; 2];
    // SAFETY: `value` is a valid AXValue and `range` is laid out as `kAXValueTypeCFRange`.
    let ok = unsafe {
        AXValueGetValue(
            value.as_CFTypeRef(),
            K_AX_VALUE_CFRANGE,
            (&raw mut range).cast(),
        )
    };
    ok.then_some((range[0], range[1]))
}

fn ax_bounds(element: &CFType) -> Option<(CGPoint, CGSize)> {
    let origin = ax_point(element, "AXPosition")?;
    let size = ax_size(element, "AXSize")?;
    (origin.x.is_finite()
        && origin.y.is_finite()
        && size.width.is_finite()
        && size.height.is_finite()
        && size.width > 0.0
        && size.height > 0.0)
        .then_some((origin, size))
}

fn live_window_title(pid: i32, window_id: u32) -> Option<String> {
    let window = find_window_element(pid, window_id, 2.0)?;
    text(&window, "AXTitle")
}

fn focused_window_title(pid: i32) -> Option<String> {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 2.0) };
    let focused = attr(&app, "AXFocusedWindow")?;
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(focused.as_CFTypeRef(), 2.0) };
    text(&focused, "AXTitle")
}

fn live_titles_for_window(pid: i32, window_id: u32, include_focused: bool) -> Vec<String> {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 2.0) };
    let mut titles = Vec::new();
    for window in children(&app, "AXWindows") {
        let mut id = 0u32;
        // SAFETY: valid element and out-pointer.
        let error = unsafe { _AXUIElementGetWindow(window.as_CFTypeRef(), &mut id) };
        if error == 0 && id == window_id {
            // SAFETY: valid element.
            unsafe { AXUIElementSetMessagingTimeout(window.as_CFTypeRef(), 2.0) };
            if let Some(title) = text(&window, "AXTitle") {
                titles.push(title);
            }
            break;
        }
    }
    if include_focused && let Some(focused) = attr(&app, "AXFocusedWindow") {
        // SAFETY: valid element.
        unsafe { AXUIElementSetMessagingTimeout(focused.as_CFTypeRef(), 2.0) };
        if let Some(title) = text(&focused, "AXTitle") {
            titles.push(title);
        }
    }
    titles
}

fn window_element(win: &Win) -> Result<CFType, String> {
    find_window_element(win.pid, win.id, 5.0).ok_or_else(|| {
        format!(
            "{} did not give window {} to read; it may have closed.",
            win.owner, win.id
        )
    })
}

struct WalkState<'a> {
    count: usize,
    out: &'a mut String,
    until: Instant,
    max_bytes: usize,
    truncated: bool,
}

fn read_ax_element(element: &CFType) -> (String, String, String) {
    let role = text(element, "AXRole").unwrap_or_default();
    let secret = text(element, "AXSubrole").as_deref() == Some("AXSecureTextField");
    let role = if secret {
        "password field".to_owned()
    } else {
        role.strip_prefix("AX").unwrap_or(&role).to_owned()
    };
    let label = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .iter()
        .find_map(|name| text(element, name).filter(|t| !t.trim().is_empty()))
        .map(|t| clip(&t))
        .unwrap_or_default();
    // What is in a password field is not shown.
    let value = if secret {
        String::new()
    } else {
        text(element, "AXValue")
            .map(|t| clip(&t))
            .unwrap_or_default()
    };
    (role, label, value)
}

fn walk_with<N, FRead, FChildren, FRecord>(
    element: &N,
    depth: usize,
    state: &mut WalkState<'_>,
    read: &FRead,
    get_children: &FChildren,
    record: &mut FRecord,
) where
    FRead: Fn(&N) -> (String, String, String),
    FChildren: Fn(&N) -> Vec<N>,
    FRecord: FnMut(&N),
{
    if state.count >= MAX_ELEMENTS
        || depth > MAX_DEPTH
        || state.out.len() >= state.max_bytes
        || Instant::now() > state.until
    {
        state.truncated = true;
        return;
    }
    record(element);
    state.count += 1;
    let (role, label, value) = read(element);
    state
        .out
        .push_str(&format!("{}[{}] {role}", "  ".repeat(depth), state.count));
    if !label.is_empty() {
        state.out.push_str(&format!(" \"{label}\""));
    }
    if !value.is_empty() && value != label {
        state.out.push_str(&format!(" = \"{value}\""));
    }
    state.out.push('\n');
    if state.out.len() > state.max_bytes {
        state.truncated = true;
        return;
    }
    for child in get_children(element) {
        if state.count >= MAX_ELEMENTS
            || depth >= MAX_DEPTH
            || state.out.len() >= state.max_bytes
            || Instant::now() > state.until
        {
            state.truncated = true;
            break;
        }
        walk_with(&child, depth + 1, state, read, get_children, record);
    }
}

fn walk(
    element: &CFType,
    depth: usize,
    tree: &mut Tree,
    out: &mut String,
    until: Instant,
    max_bytes: usize,
) -> bool {
    let mut state = WalkState {
        count: tree.elements.len(),
        out,
        until,
        max_bytes,
        truncated: false,
    };
    walk_with(
        element,
        depth,
        &mut state,
        &read_ax_element,
        &|el| children(el, "AXChildren"),
        &mut |el| tree.elements.push(el.clone()),
    );
    state.truncated
}

/// Applies the hard UTF-8 safe byte cap to a rendered AX tree string.
///
/// When `truncated` is true (e.g., `walk` stopped at an exact byte boundary while unvisited
/// elements remained), `\n[truncated]` is always appended while strictly preserving
/// `result.len() <= max_bytes`.
pub fn bound_tree_output(raw: &str, max_bytes: usize, truncated: bool) -> (String, bool) {
    if !truncated {
        return truncate_utf8_bytes(raw, max_bytes);
    }
    if max_bytes == 0 {
        return (String::new(), true);
    }
    if max_bytes >= TRUNCATED_MARKER.len() {
        let keep = raw.floor_char_boundary((max_bytes - TRUNCATED_MARKER.len()).min(raw.len()));
        let mut out = String::with_capacity(keep + TRUNCATED_MARKER.len());
        out.push_str(&raw[..keep]);
        out.push_str(TRUNCATED_MARKER);
        return (out, true);
    }
    let marker = TRUNCATED_MARKER.trim_start_matches('\n');
    let keep = marker.floor_char_boundary(max_bytes);
    (marker[..keep].to_owned(), true)
}

/// Reads the window's tree up to `max_bytes`: the bounded text for the bot, the numbered elements,
/// and whether the output was truncated. Refuses fail-closed if the window or its live AX title is
/// denylisted.
pub fn look_bounded(
    win: &Win,
    denylist: &Denylist,
    max_bytes: usize,
) -> Result<(String, Tree, bool), String> {
    check_window_allowed(win, denylist)?;
    let root = window_element(win)?;
    // Without Screen Recording, CGWindowName can be empty; re-check the live AX title fail-closed.
    let live_title = text(&root, "AXTitle").unwrap_or_default();
    let effective_title = if win.title.is_empty() {
        live_title.as_str()
    } else {
        win.title.as_str()
    };
    check_live_title_allowed(
        &win.owner,
        win.bundle_id.as_deref(),
        Some(&live_title),
        denylist,
    )?;
    let mut tree = Tree {
        pid: win.pid,
        window: win.id,
        owner: win.owner.clone(),
        bundle_id: win.bundle_id.clone(),
        title: effective_title.to_owned(),
        elements: Vec::new(),
    };
    let mut out = format!(
        "{}: window {} \"{}\"\n",
        win.owner,
        win.id,
        clip(effective_title)
    );
    let walk_truncated = walk(
        &root,
        0,
        &mut tree,
        &mut out,
        Instant::now() + READ_TIME,
        max_bytes,
    );
    let element_capped = tree.elements.len() >= MAX_ELEMENTS;
    if element_capped {
        out.push_str(&format!("[cut at {MAX_ELEMENTS} elements]\n"));
    }
    let (bounded, truncated) = bound_tree_output(&out, max_bytes, walk_truncated);
    Ok((bounded, tree, truncated || element_capped))
}

/// Reads the window's tree bounded to `MAX_TREE_BYTES`: the text for the bot, and the elements it numbered.
pub fn look(win: &Win, denylist: &Denylist) -> Result<(String, Tree), String> {
    let (out, tree, _) = look_bounded(win, denylist, MAX_TREE_BYTES)?;
    Ok((out, tree))
}

/// Builds a bounded active-window context snapshot for the frontmost non-Bate window, respecting
/// the sensitive-app denylist fail-closed and returning a graceful fallback when macOS permissions
/// are missing.
pub fn active_context(denylist: &Denylist) -> Result<ActiveContext, String> {
    let permissions = Permissions {
        accessibility: trusted(),
        screen_recording: can_capture(),
    };
    let raw = raw_windows();
    active_context_with(&raw, permissions, denylist, |win, dl, max_bytes| {
        let (summary, tree, truncated) = look_bounded(win, dl, max_bytes)?;
        let title = (!tree.title.is_empty()).then_some(tree.title);
        Ok((title, summary, truncated))
    })
}

/// Pure, testable core of `active_context`.
pub fn active_context_with<F>(
    raw_wins: &[Win],
    permissions: Permissions,
    denylist: &Denylist,
    read_tree: F,
) -> Result<ActiveContext, String>
where
    F: FnOnce(&Win, &Denylist, usize) -> Result<(Option<String>, String, bool), String>,
{
    let front = raw_wins.iter().find(|w| !w.is_bate());
    if let Some(win) = front {
        // Always enforce the denylist fail-closed before inspecting permissions or metadata.
        check_window_allowed(win, denylist)?;
    }

    if !permissions.accessibility {
        let (app, bundle_id, title) = match front {
            Some(win) => (
                Some(clip(&win.owner)),
                win.bundle_id.clone(),
                (!win.title.is_empty()).then(|| clip(&win.title)),
            ),
            None => (None, None, None),
        };
        return Ok(ActiveContext::permission_fallback(
            app,
            bundle_id,
            title,
            permissions,
        ));
    }

    let (permission_missing, guidance) = ActiveContext::permission_notice(permissions);
    let Some(win) = front else {
        return Ok(ActiveContext {
            app: None,
            bundle_id: None,
            title: None,
            ax_summary: String::new(),
            truncated: false,
            permissions,
            permission_missing,
            guidance,
        }
        .into_bounded(MAX_CONTEXT_BYTES));
    };

    match read_tree(win, denylist, MAX_CONTEXT_BYTES) {
        Ok((live_title, ax_summary, truncated)) => {
            let title = live_title
                .filter(|t| !t.is_empty())
                .or_else(|| (!win.title.is_empty()).then(|| win.title.clone()))
                .map(|t| clip(&t));
            if let Some(ref t) = title
                && denylist.is_sensitive_app(&win.owner, win.bundle_id.as_deref(), Some(t))
            {
                return Err(SENSITIVE_APP_ERROR.into());
            }
            Ok(ActiveContext {
                app: Some(clip(&win.owner)),
                bundle_id: win.bundle_id.clone(),
                title,
                ax_summary,
                truncated,
                permissions,
                permission_missing,
                guidance,
            }
            .into_bounded(MAX_CONTEXT_BYTES))
        }
        Err(e) if e == SENSITIVE_APP_ERROR => Err(e),
        Err(e) if e.contains("Accessibility is not allowed") => {
            let denied = Permissions {
                accessibility: false,
                screen_recording: permissions.screen_recording,
            };
            Ok(ActiveContext::permission_fallback(
                Some(clip(&win.owner)),
                win.bundle_id.clone(),
                (!win.title.is_empty()).then(|| clip(&win.title)),
                denied,
            ))
        }
        Err(_) => Ok(ActiveContext {
            app: Some(clip(&win.owner)),
            bundle_id: win.bundle_id.clone(),
            title: (!win.title.is_empty()).then(|| clip(&win.title)),
            ax_summary: String::new(),
            truncated: false,
            permissions,
            permission_missing,
            guidance,
        }
        .into_bounded(MAX_CONTEXT_BYTES)),
    }
}

pub fn press(tree: &Tree, number: u32, denylist: &Denylist) -> Result<String, String> {
    press_with(
        tree,
        number,
        denylist,
        || tree.live_title(),
        |element| {
            let action = CFString::new("AXPress");
            // SAFETY: valid element and action name.
            let error = unsafe {
                AXUIElementPerformAction(
                    element.as_CFTypeRef(),
                    action.as_concrete_TypeRef().cast(),
                )
            };
            match error {
                0 => Ok(()),
                n => Err(why(n)),
            }
        },
    )
}

fn press_with<FT, FA>(
    tree: &Tree,
    number: u32,
    denylist: &Denylist,
    live_title: FT,
    perform: FA,
) -> Result<String, String>
where
    FT: FnOnce() -> Option<String>,
    FA: FnOnce(&CFType) -> Result<(), String>,
{
    tree.check_allowed_with_live_title(denylist, live_title)?;
    let element = tree.element(number)?;
    perform(element)?;
    Ok(format!("Pressed element {number}."))
}

fn set(element: &CFType, name: &str, value: &CFType) -> Result<(), String> {
    let name = CFString::new(name);
    // SAFETY: valid element, name and value.
    let error = unsafe {
        AXUIElementSetAttributeValue(
            element.as_CFTypeRef(),
            name.as_concrete_TypeRef().cast(),
            value.as_CFTypeRef(),
        )
    };
    match error {
        0 => Ok(()),
        n => Err(why(n)),
    }
}

pub fn set_value(
    tree: &Tree,
    number: u32,
    value: &str,
    denylist: &Denylist,
) -> Result<String, String> {
    set_value_with(
        tree,
        number,
        value,
        denylist,
        || tree.live_title(),
        |element, value| set(element, "AXValue", &CFString::new(value).as_CFType()),
    )
}

fn set_value_with<FT, FS>(
    tree: &Tree,
    number: u32,
    value: &str,
    denylist: &Denylist,
    live_title: FT,
    apply: FS,
) -> Result<String, String>
where
    FT: FnOnce() -> Option<String>,
    FS: FnOnce(&CFType, &str) -> Result<(), String>,
{
    tree.check_allowed_with_live_title(denylist, live_title)?;
    let element = tree.element(number)?;
    apply(element, value)?;
    Ok(format!("Set element {number}."))
}

/// Splits `text` into non-empty UTF-8 slices of at most `TYPE_CHUNK_CHARS` characters each,
/// always on `char` boundaries.
pub fn chunk_type_text(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for (idx, _) in text.char_indices() {
        if count == TYPE_CHUNK_CHARS {
            chunks.push(&text[start..idx]);
            start = idx;
            count = 0;
        }
        count += 1;
    }
    if start < text.len() {
        chunks.push(&text[start..]);
    }
    chunks
}

/// Maps a normalized key name to its macOS virtual key code (`HIToolbox/Events.h`).
pub fn key_code_for(key: &str) -> Option<u16> {
    match key {
        "a" => Some(0x00),
        "s" => Some(0x01),
        "d" => Some(0x02),
        "f" => Some(0x03),
        "h" => Some(0x04),
        "g" => Some(0x05),
        "z" => Some(0x06),
        "x" => Some(0x07),
        "c" => Some(0x08),
        "v" => Some(0x09),
        "b" => Some(0x0B),
        "q" => Some(0x0C),
        "w" => Some(0x0D),
        "e" => Some(0x0E),
        "r" => Some(0x0F),
        "y" => Some(0x10),
        "t" => Some(0x11),
        "1" => Some(0x12),
        "2" => Some(0x13),
        "3" => Some(0x14),
        "4" => Some(0x15),
        "6" => Some(0x16),
        "5" => Some(0x17),
        "=" => Some(0x18),
        "9" => Some(0x19),
        "7" => Some(0x1A),
        "-" => Some(0x1B),
        "8" => Some(0x1C),
        "0" => Some(0x1D),
        "]" => Some(0x1E),
        "o" => Some(0x1F),
        "u" => Some(0x20),
        "[" => Some(0x21),
        "i" => Some(0x22),
        "p" => Some(0x23),
        "return" | "enter" => Some(0x24),
        "l" => Some(0x25),
        "j" => Some(0x26),
        "'" => Some(0x27),
        "k" => Some(0x28),
        ";" => Some(0x29),
        "\\" => Some(0x2A),
        "," => Some(0x2B),
        "/" => Some(0x2C),
        "n" => Some(0x2D),
        "m" => Some(0x2E),
        "." => Some(0x2F),
        "tab" => Some(0x30),
        "space" => Some(0x31),
        "`" => Some(0x32),
        "delete" | "backspace" => Some(0x33),
        "escape" | "esc" => Some(0x35),
        "f5" => Some(0x60),
        "f6" => Some(0x61),
        "f7" => Some(0x62),
        "f3" => Some(0x63),
        "f8" => Some(0x64),
        "f9" => Some(0x65),
        "f11" => Some(0x67),
        "f10" => Some(0x6D),
        "f12" => Some(0x6F),
        "home" => Some(0x73),
        "page_up" => Some(0x74),
        "forward_delete" => Some(0x75),
        "f4" => Some(0x76),
        "end" => Some(0x77),
        "f2" => Some(0x78),
        "page_down" => Some(0x79),
        "f1" => Some(0x7A),
        "left" => Some(0x7B),
        "right" => Some(0x7C),
        "down" => Some(0x7D),
        "up" => Some(0x7E),
        _ => None,
    }
}

/// Converts a slice of `Modifier` values into a `CGEventFlags` bitmask.
pub fn modifier_flags(mods: &[Modifier]) -> u64 {
    mods.iter().fold(0u64, |flags, m| {
        flags
            | match m {
                Modifier::Shift => K_CG_EVENT_FLAG_SHIFT,
                Modifier::Control => K_CG_EVENT_FLAG_CONTROL,
                Modifier::Option => K_CG_EVENT_FLAG_OPTION,
                Modifier::Command => K_CG_EVENT_FLAG_COMMAND,
            }
    })
}

/// Resolves a window-relative `(x, y)` click coordinate into a screen `CGPoint`, failing closed
/// if the point lies outside `[0, width] x [0, height]` or any coordinate is non-finite.
fn resolve_window_point(origin: CGPoint, size: CGSize, x: f64, y: f64) -> Result<CGPoint, String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("Click coordinates must be finite numbers.".into());
    }
    if !origin.x.is_finite()
        || !origin.y.is_finite()
        || !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return Err("Target window has invalid bounds.".into());
    }
    // The window holds `[origin, origin + size)`: its far edge is the next thing's.
    if !(0.0..size.width).contains(&x) || !(0.0..size.height).contains(&y) {
        return Err(format!(
            "Click ({x}, {y}) is outside the window bounds ({}x{}).",
            size.width, size.height
        ));
    }
    Ok(CGPoint {
        x: origin.x + x,
        y: origin.y + y,
    })
}

fn menu_label_matches(candidate: &str, wanted: &str) -> bool {
    candidate.trim().to_lowercase() == wanted.trim().to_lowercase()
}

fn find_menu_child(container: &CFType, label: &str) -> Option<CFType> {
    children(container, "AXChildren")
        .into_iter()
        .find(|child| text(child, "AXTitle").is_some_and(|t| menu_label_matches(&t, label)))
}

fn post_mouse(event_type: u32, point: CGPoint, click_state: Option<i64>) -> Result<(), String> {
    // SAFETY: null source uses combined state; released via `OwnedCf`.
    let event = OwnedCf::new(unsafe {
        CGEventCreateMouseEvent(null(), event_type, point, K_CG_MOUSE_BUTTON_LEFT)
    })
    .ok_or_else(|| "Could not create mouse event.".to_owned())?;
    if let Some(clicks) = click_state {
        // SAFETY: valid event and integer field constant.
        unsafe {
            CGEventSetIntegerValueField(event.as_ptr(), K_CG_MOUSE_EVENT_CLICK_STATE, clicks);
        }
    }
    // SAFETY: valid event and tap location.
    unsafe { CGEventPost(K_CG_HID_EVENT_TAP, event.as_ptr()) };
    Ok(())
}

/// Checks both the window metadata and live AX titles against the denylist before an action.
fn check_window_live_allowed(win: &Win, denylist: &Denylist) -> Result<(), String> {
    check_window_allowed(win, denylist)?;
    for title in live_titles_for_window(win.pid, win.id, true) {
        check_live_title_allowed(&win.owner, win.bundle_id.as_deref(), Some(&title), denylist)?;
    }
    Ok(())
}

/// Types `text` into the element (focused first) or into what has the focus, posting paced chunks
/// of key events to the app's process so fast typing does not drop characters while the user's
/// front app and pointer stay where they are.
pub fn type_text(
    win: &Win,
    tree: Option<(&Tree, u32)>,
    text: &str,
    denylist: &Denylist,
) -> Result<String, String> {
    type_text_with(
        win,
        tree,
        text,
        denylist,
        |win, tree| {
            let mut titles = Vec::new();
            if let Some(tree) = tree {
                if let Some(title) = tree.live_title() {
                    titles.push(title);
                }
                if let Some(title) = focused_window_title(win.pid) {
                    titles.push(title);
                }
            } else {
                titles.extend(live_titles_for_window(win.pid, win.id, true));
            }
            titles
        },
        |element| set(element, "AXFocused", &CFBoolean::true_value().as_CFType()),
        |pid, text| {
            for (i, chunk) in chunk_type_text(text).iter().enumerate() {
                if i > 0 {
                    thread::sleep(TYPE_CHUNK_PAUSE);
                }
                for c in chunk.chars() {
                    let mut units = [0u16; 2];
                    match c {
                        '\n' => key(pid, 0x24, &[]),
                        '\t' => key(pid, 0x30, &[]),
                        c => key(pid, 0, c.encode_utf16(&mut units)),
                    }
                }
            }
        },
    )
}

fn type_text_with<FT, FF, FK>(
    win: &Win,
    tree: Option<(&Tree, u32)>,
    text: &str,
    denylist: &Denylist,
    live_titles: FT,
    focus: FF,
    post_keys: FK,
) -> Result<String, String>
where
    FT: FnOnce(&Win, Option<&Tree>) -> Vec<String>,
    FF: FnOnce(&CFType) -> Result<(), String>,
    FK: FnOnce(i32, &str),
{
    check_window_allowed(win, denylist)?;
    if let Some((tree, _)) = tree {
        tree.check_allowed(denylist)?;
    }
    for title in live_titles(win, tree.map(|(t, _)| t)) {
        check_live_title_allowed(&win.owner, win.bundle_id.as_deref(), Some(&title), denylist)?;
        if let Some((tree, _)) = tree {
            check_live_title_allowed(
                &tree.owner,
                tree.bundle_id.as_deref(),
                Some(&title),
                denylist,
            )?;
        }
    }
    if let Some((tree, number)) = tree {
        focus(tree.element(number)?)?;
    }
    post_keys(win.pid, text);
    Ok(format!("Typed {} characters.", text.chars().count()))
}

/// A key press and release for the app `pid`; `units` is the text the key types, if any.
fn key(pid: i32, code: u16, units: &[u16]) {
    for down in [true, false] {
        // SAFETY: a null source is the combined state; the event is released via `OwnedCf`.
        let Some(event) = OwnedCf::new(unsafe { CGEventCreateKeyboardEvent(null(), code, down) })
        else {
            return;
        };
        // SAFETY: valid event; no modifier the user holds goes with the key.
        unsafe {
            CGEventSetFlags(event.as_ptr(), 0);
            if !units.is_empty() {
                CGEventKeyboardSetUnicodeString(event.as_ptr(), units.len(), units.as_ptr());
            }
            CGEventPostToPid(pid, event.as_ptr());
        }
    }
}

/// Focuses the app/window and posts a key chord (key down + key up with modifier flags) to the
/// app's process alone, so that no other app gets it if the focus moves meanwhile.
/// Refuses fail-closed if the window or its live title matches the denylist.
pub fn key_chord(
    win: &Win,
    key: &str,
    modifiers: &[Modifier],
    denylist: &Denylist,
) -> Result<String, String> {
    check_window_live_allowed(win, denylist)?;
    let code = key_code_for(key).ok_or_else(|| format!("Unsupported key `{key}`."))?;
    let flags = modifier_flags(modifiers);
    let _ = focus_window(win)?;
    if !settled(|| keys_reach(&every_layer(), focused_pid(), win)) {
        return Err(format!(
            "Window {} of {} did not get the keyboard focus, or another window covers it; nothing was sent.",
            win.id, win.owner
        ));
    }
    check_window_live_allowed(win, denylist)?;
    for down in [true, false] {
        // SAFETY: null source uses combined state; released via `OwnedCf`.
        let event = OwnedCf::new(unsafe { CGEventCreateKeyboardEvent(null(), code, down) })
            .ok_or_else(|| "Could not create keyboard event.".to_owned())?;
        // SAFETY: valid event and process id.
        unsafe {
            CGEventSetFlags(event.as_ptr(), flags);
            CGEventPostToPid(win.pid, event.as_ptr());
        }
    }
    let chord = if modifiers.is_empty() {
        key.to_owned()
    } else {
        let mut parts: Vec<&str> = modifiers.iter().map(|m| m.as_str()).collect();
        parts.push(key);
        parts.join("+")
    };
    Ok(format!("Pressed {chord} in {}.", win.owner))
}

/// Walks the app's `AXMenuBar` along `path` (up to 5 segments) and triggers `AXPress` on the leaf.
/// Refuses fail-closed if the window or its live title matches the denylist.
pub fn menu(win: &Win, path: &[String], denylist: &Denylist) -> Result<String, String> {
    check_window_live_allowed(win, denylist)?;
    if path.is_empty() {
        return Err("Menu path cannot be empty.".into());
    }
    let app = app_element(win.pid);
    let menu_bar = attr(&app, "AXMenuBar")
        .ok_or_else(|| format!("{} has no accessible menu bar.", win.owner))?;
    let mut current = find_menu_child(&menu_bar, &path[0])
        .ok_or_else(|| format!("Menu item `{}` not found in {}.", path[0], win.owner))?;
    for (idx, segment) in path.iter().enumerate().skip(1) {
        let submenu = children(&current, "AXChildren")
            .into_iter()
            .find(|c| text(c, "AXRole").as_deref() == Some("AXMenu"))
            .ok_or_else(|| {
                format!(
                    "Menu `{}` in {} has no submenu for `{segment}`.",
                    path[..idx].join(" > "),
                    win.owner
                )
            })?;
        current = find_menu_child(&submenu, segment).ok_or_else(|| {
            format!(
                "Menu item `{}` not found in {}.",
                path[..=idx].join(" > "),
                win.owner
            )
        })?;
    }
    let action = CFString::new("AXPress");
    // SAFETY: valid element and action name.
    let error = unsafe {
        AXUIElementPerformAction(current.as_CFTypeRef(), action.as_concrete_TypeRef().cast())
    };
    match error {
        0 => Ok(format!(
            "Invoked menu {} in {}.",
            path.join(" > "),
            win.owner
        )),
        n => Err(why(n)),
    }
}

/// Focuses the window (and optional element) and posts a pixel-unit scroll wheel event.
/// Refuses fail-closed if the window, tree, or live title matches the denylist.
pub fn scroll(
    win: &Win,
    tree: Option<(&Tree, u32)>,
    dx: i32,
    dy: i32,
    denylist: &Denylist,
) -> Result<String, String> {
    check_window_live_allowed(win, denylist)?;
    if let Some((tree, _)) = tree {
        tree.check_allowed(denylist)?;
    }
    let window = focus_window(win)?;
    let (target_element, target_desc) = match tree {
        Some((tree, number)) => {
            let element = tree.element(number)?;
            set(element, "AXFocused", &CFBoolean::true_value().as_CFType())?;
            (Some(element), format!("element {number} in {}", win.owner))
        }
        None => (None, win.owner.clone()),
    };
    // The wheel event goes wherever the pointer is: put it on the target, or send nothing.
    let (origin, size) = target_element
        .and_then(ax_bounds)
        .or_else(|| ax_bounds(&window))
        .ok_or_else(|| format!("Could not read where {target_desc} is."))?;
    let center = CGPoint {
        x: origin.x + size.width / 2.0,
        y: origin.y + size.height / 2.0,
    };
    if !center.x.is_finite() || !center.y.is_finite() {
        return Err(format!("{target_desc} has invalid bounds."));
    }
    reaches(win, center)?;
    post_mouse(K_CG_EVENT_MOUSE_MOVED, center, None)?;
    // SAFETY: non-variadic CoreGraphics scroll wheel constructor; released via `OwnedCf`.
    let event = OwnedCf::new(unsafe {
        CGEventCreateScrollWheelEvent2(null(), K_CG_SCROLL_EVENT_UNIT_PIXEL, 2, dy, dx, 0)
    })
    .ok_or_else(|| "Could not create scroll event.".to_owned())?;
    // SAFETY: valid event and tap location.
    unsafe { CGEventPost(K_CG_HID_EVENT_TAP, event.as_ptr()) };
    Ok(format!("Scrolled {target_desc} by (dx={dx}, dy={dy})."))
}

/// Focuses the window, verifies `(x, y)` lies within the window's bounds, and posts a click or
/// double-click at the corresponding screen point. Refuses fail-closed if denylisted.
pub fn click(
    win: &Win,
    x: f64,
    y: f64,
    double: bool,
    denylist: &Denylist,
) -> Result<String, String> {
    check_window_live_allowed(win, denylist)?;
    let window = focus_window(win)?;
    let (origin, size) = ax_bounds(&window).ok_or_else(|| {
        format!(
            "Could not read bounds of window {} of {}.",
            win.id, win.owner
        )
    })?;
    let point = resolve_window_point(origin, size, x, y)?;
    reaches(win, point)?;
    post_mouse(K_CG_EVENT_MOUSE_MOVED, point, None)?;
    post_mouse(K_CG_EVENT_LEFT_MOUSE_DOWN, point, Some(1))?;
    post_mouse(K_CG_EVENT_LEFT_MOUSE_UP, point, Some(1))?;
    if double {
        post_mouse(K_CG_EVENT_LEFT_MOUSE_DOWN, point, Some(2))?;
        post_mouse(K_CG_EVENT_LEFT_MOUSE_UP, point, Some(2))?;
    }
    let x = if x == 0.0 { 0.0 } else { x };
    let y = if y == 0.0 { 0.0 } else { y };
    if double {
        Ok(format!("Double-clicked ({x}, {y}) in {}.", win.owner))
    } else {
        Ok(format!("Clicked ({x}, {y}) in {}.", win.owner))
    }
}

/// What a picture is of.
#[derive(Clone, Copy, Debug)]
pub enum Of {
    /// The main display.
    Screen,
    /// One window, without its shadow.
    Window(u32),
    /// What is drawn there.
    Area(Area),
}

/// Arguments for `/usr/sbin/screencapture`: silent PNG of `of` written to `out_path`.
pub fn screencapture_args(of: Of, out_path: &Path) -> Vec<OsString> {
    match of {
        Of::Area(a) => vec![
            OsString::from("-x"),
            OsString::from("-t"),
            OsString::from("png"),
            OsString::from("-R"),
            OsString::from(format!("{},{},{},{}", a.x, a.y, a.width, a.height)),
            out_path.as_os_str().to_os_string(),
        ],
        Of::Window(id) => vec![
            OsString::from("-x"),
            OsString::from("-o"),
            OsString::from("-t"),
            OsString::from("png"),
            OsString::from("-l"),
            OsString::from(id.to_string()),
            out_path.as_os_str().to_os_string(),
        ],
        Of::Screen => vec![
            OsString::from("-x"),
            OsString::from("-t"),
            OsString::from("png"),
            out_path.as_os_str().to_os_string(),
        ],
    }
}

/// Validates that `bytes` is a non-empty PNG within `max_bytes`.
pub fn validate_png_bytes(bytes: &[u8], max_bytes: usize) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("Screen capture produced an empty file.".into());
    }
    if bytes.len() > max_bytes {
        return Err(format!(
            "Screen capture exceeds the {max_bytes}-byte limit."
        ));
    }
    if !bytes.starts_with(PNG_MAGIC) {
        return Err("Screen capture did not produce a valid PNG.".into());
    }
    Ok(())
}

/// A private `0600` temp file in a private `0700` folder of its own in `std::env::temp_dir()`,
/// both removed on drop: whatever mode `screencapture` leaves the file in, no one else can
/// reach it through the folder.
struct TempCaptureFile {
    dir: PathBuf,
    path: PathBuf,
}

impl TempCaptureFile {
    fn create() -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..8 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let dir = tmp.join(format!("bate-capture-{pid}-{nanos}-{seq}"));
            match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Could not create capture temp folder: {e}")),
            }
            let path = dir.join("capture.png");
            let made = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(O_NOFOLLOW)
                .open(&path);
            let file = Self { dir, path };
            return match made {
                Ok(_) => Ok(file),
                Err(e) => Err(format!("Could not create capture temp file: {e}")),
            };
        }
        Err("Could not allocate a unique capture temp folder.".into())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCaptureFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Fallback capture via `/usr/sbin/screencapture` for macOS 14+/15+ where
/// `CGWindowListCreateImage*` returns null. Killed when it takes over `READ_TIME`.
fn capture_via_screencapture(of: Of) -> Result<Vec<u8>, String> {
    let tmp = TempCaptureFile::create()?;
    let mut child = Command::new(SCREENCAPTURE_PATH)
        .args(screencapture_args(of, tmp.path()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start screencapture: {e}"))?;
    // Read off this thread: a child that hangs with stderr open must not hold the wait.
    let stderr = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut stderr)
                .take(MAX_STDERR_BYTES as u64)
                .read_to_end(&mut buf);
            // The rest is drained so the child never blocks writing it.
            let _ = io::copy(&mut stderr, &mut io::sink());
            buf
        })
    });
    let end = Instant::now() + READ_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("screencapture took too long and was stopped.".into());
            }
            Err(e) => return Err(format!("Could not wait for screencapture: {e}")),
        }
    };
    let stderr_buf = stderr
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr_buf);
        let detail = detail.trim();
        return Err(if detail.is_empty() {
            format!("screencapture failed ({status}).")
        } else {
            format!("screencapture failed ({status}): {detail}")
        });
    }
    let max_bytes = proto::desktop::MAX_FRAME;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(tmp.path())
        .map_err(|e| format!("Could not read screencapture output: {e}"))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read screencapture output: {e}"))?;
    validate_png_bytes(&bytes, max_bytes)?;
    Ok(bytes)
}

/// A PNG of the window, even where other windows cover it. Refuses fail-closed if denylisted.
pub fn screenshot(win: &Win, denylist: &Denylist) -> Result<Vec<u8>, String> {
    check_window_allowed(win, denylist)?;
    // Only this window (8), without its shadow (1).
    // SAFETY: plain call; the image is ours and `encode` releases it.
    let image = unsafe { CGWindowListCreateImage(null_rect(), 8, win.id, 1) };
    if image.is_null() {
        return capture_via_screencapture(Of::Window(win.id))
            .map_err(|_| format!("Could not take a picture of window {}.", win.id));
    }
    encode(image)
}

/// The rectangle that means "as big as what is listed".
fn null_rect() -> CGRect {
    CGRect {
        origin: CGPoint {
            x: f64::INFINITY,
            y: f64::INFINITY,
        },
        size: CGSize {
            width: 0.0,
            height: 0.0,
        },
    }
}

/// A `CFArray` of raw `CGWindowID` values (with null callbacks, as CoreGraphics expects).
fn window_id_array(ids: &[u32]) -> Option<CFType> {
    let raw_ids: Vec<Raw> = ids
        .iter()
        .map(|&id| std::ptr::without_provenance(id as usize))
        .collect();
    let values = if raw_ids.is_empty() {
        null()
    } else {
        raw_ids.as_ptr()
    };
    // SAFETY: `values` points to `raw_ids.len()` pointer-sized window IDs (or null when empty);
    // null callbacks tell CoreFoundation to store raw values without retain/release.
    let array = unsafe { CFArrayCreate(null(), values, raw_ids.len() as CFIndex, null()) };
    // SAFETY: the array is ours (create rule); `CFType` releases it on drop.
    (!array.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(array.cast()) })
}

/// A window as `CGWindowListCopyWindowInfo` lists it, whatever is not known of it.
struct Listed {
    /// Its `owner` is empty and its size 0 when they are not known.
    win: Win,
    /// It has a number a picture can be drawn by.
    numbered: bool,
    /// Where it is, if that is known.
    place: Option<Area>,
    alpha: f64,
}

/// Everything on screen: the desktop, the menu bar and the sheets of macOS too.
fn listed() -> Result<Vec<Listed>, String> {
    // On screen only (1).
    // SAFETY: plain call; the list is ours (create rule).
    let list = unsafe { CGWindowListCopyWindowInfo(1, 0) };
    if list.is_null() {
        return Err("Could not list the windows.".into());
    }
    // SAFETY: the copy is ours (create rule).
    let list = unsafe { CFType::wrap_under_create_rule(list as CFTypeRef) };
    // SAFETY: `list` is a CFArray, which that call returns.
    let count = unsafe { CFArrayGetCount(list.as_CFTypeRef().cast()) };
    let mut programs = HashMap::new();
    let one = |i| {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        let pid = int(get(entry, "kCGWindowOwnerPID")).unwrap_or(0) as i32;
        let (exe, bundle_id) = program(pid, &mut programs);
        let id = int(get(entry, "kCGWindowNumber")).and_then(|n| u32::try_from(n).ok());
        let place = get(entry, "kCGWindowBounds").and_then(|bounds| {
            let float_of = |key| float(get(bounds.as_CFTypeRef(), key));
            Some(Area {
                x: float_of("X")?,
                y: float_of("Y")?,
                width: float_of("Width")?,
                height: float_of("Height")?,
            })
        });
        Listed {
            win: Win {
                id: id.unwrap_or(0),
                pid,
                owner: string(get(entry, "kCGWindowOwnerName")).unwrap_or_default(),
                bundle_id,
                exe,
                title: string(get(entry, "kCGWindowName")).unwrap_or_default(),
                width: place.map_or(0, |p| p.width.round() as i64),
                height: place.map_or(0, |p| p.height.round() as i64),
                layer: int(get(entry, "kCGWindowLayer")).unwrap_or(0),
                x: place.map_or(0.0, |p| p.x),
                y: place.map_or(0.0, |p| p.y),
            },
            numbered: id.is_some(),
            place,
            alpha: float(get(entry, "kCGWindowAlpha")).unwrap_or(1.0),
        }
    };
    Ok((0..count).map(one).collect())
}

/// A picture of what the windows `ids` draw within `bounds`, null when macOS gives none.
fn draw(bounds: CGRect, ids: &[u32]) -> Result<Raw, String> {
    let ids = window_id_array(ids).ok_or("Could not list the windows.")?;
    // SAFETY: plain call; the array outlives it, and the image is the caller's to release.
    Ok(unsafe { CGWindowListCreateImageFromArray(bounds, ids.as_CFTypeRef(), 0) })
}

/// A PNG of the main display, drawn from every window on screen but Bate's own: Quick Ask's
/// panel, which is up while it asks, is not in the picture. Refuses fail-closed if ANY visible
/// on-screen window matches the denylist.
pub fn screen(denylist: &Denylist) -> Result<Vec<u8>, String> {
    let others: Vec<Listed> = (listed()?.into_iter())
        .filter(|l| !l.win.is_bate())
        .collect();
    let seen = |l: &&Listed| {
        l.alpha > 0.0 && l.win.width >= 2 && l.win.height >= 2 && !l.win.owner.is_empty()
    };
    let visible: Vec<Win> = (others.iter().filter(seen))
        .map(|l| l.win.clone())
        .collect();
    // Fail closed if any visible on-screen window is sensitive (password manager, banking, auth).
    check_screen_allowed(&visible, denylist)?;
    let ids: Vec<u32> = (others.iter().filter(|l| l.numbered))
        .map(|l| l.win.id)
        .collect();
    // SAFETY: plain calls.
    let bounds = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let image = draw(bounds, &ids)?;
    if image.is_null() {
        // `screencapture` draws every window, Bate's too (a Quick Ask panel, a secret's
        // card): it is used only while none is on screen, before and after.
        if bate_shown() {
            return Err(
                "Could not take a picture of the screen while a Bate window is on it.".into(),
            );
        }
        let png = capture_via_screencapture(Of::Screen)
            .map_err(|_| "Could not take a picture of the screen.".to_owned())?;
        if bate_shown() {
            return Err(
                "Could not take a picture of the screen while a Bate window is on it.".into(),
            );
        }
        return Ok(png);
    }
    encode(image)
}

/// The windows a picture of `area` may be drawn from. Refused when one of a protected app is in
/// it, or one of which it is not known whose it is or where: what would be in the picture must be
/// known. One of a protected app beside it is only left out.
fn may_be_in(area: &Area, on_screen: &[Listed], denylist: &Denylist) -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    for l in on_screen {
        if l.alpha <= 0.0 || l.win.is_bate() {
            continue;
        }
        let within = l.place.is_none_or(|place| place.overlaps(area));
        if within && (l.place.is_none() || l.win.owner.is_empty()) {
            return Err(
                "No picture was taken: Bate cannot tell which app is in that part of the screen."
                    .into(),
            );
        }
        let allowed = check_window_allowed(&l.win, denylist).is_ok();
        if within && !allowed {
            return Err(format!(
                "No picture was taken: {} is in that part of the screen, and it is protected.",
                clip(&l.win.owner)
            ));
        }
        if allowed && l.numbered {
            ids.push(l.win.id);
        }
    }
    Ok(ids)
}

/// Whether a window of Bate's that `screencapture` would draw is in `area`.
fn bate_in(area: &Area, on_screen: &[Listed]) -> bool {
    on_screen.iter().any(|l| {
        l.place.is_none_or(|place| place.overlaps(area))
            && blocks_capture(l.win.is_bate(), l.win.layer, l.win.height as f64)
    })
}

/// A PNG of `area`, without Bate's own windows. Refused as [`may_be_in`] says, of what is on screen
/// before the picture is taken and after it.
pub fn area(area: &Area, denylist: &Denylist) -> Result<Vec<u8>, String> {
    let ids = may_be_in(area, &listed()?, denylist)?;
    let bounds = CGRect {
        origin: CGPoint {
            x: area.x,
            y: area.y,
        },
        size: CGSize {
            width: area.width,
            height: area.height,
        },
    };
    let image = draw(bounds, &ids)?;
    let png = if image.is_null() {
        // `screencapture` draws every window, Bate's too. What the box was drawn on may still be
        // there for a moment.
        const BATE: &str = "No picture was taken: a Bate window is in that part of the screen.";
        if !settled(|| listed().is_ok_and(|now| !bate_in(area, &now))) {
            return Err(BATE.into());
        }
        // It took a moment, and `screencapture` is not told which windows to draw.
        may_be_in(area, &listed()?, denylist)?;
        let png = capture_via_screencapture(Of::Area(*area))
            .map_err(|_| "Could not take a picture of that part of the screen.".to_owned())?;
        if bate_in(area, &listed()?) {
            return Err(BATE.into());
        }
        png
    } else {
        encode(image)?
    };
    may_be_in(area, &listed()?, denylist)?;
    Ok(png)
}

/// `NSStatusWindowLevel`: the layer of a menu-bar status item, and of the Quick Ask panel.
const STATUS_LAYER: i64 = 25;
/// Taller than any menu bar: a status-layer window this low is a status item, not a panel.
const MENU_BAR_MAX_HEIGHT: f64 = 50.0;

/// Whether a window keeps `screencapture` from drawing the screen: one of Bate's, but not its
/// menu-bar status item, which shows only Bate's icon and is up as long as Bate runs. The Quick
/// Ask panel shares the status item's layer, so the window's height tells them apart.
fn blocks_capture(bate: bool, layer: i64, height: f64) -> bool {
    bate && !(layer == STATUS_LAYER && height <= MENU_BAR_MAX_HEIGHT)
}

/// Whether a window of Bate's other than its status item is on screen now, at any layer. Fails
/// closed: true when the windows cannot be listed, or an entry lacks its layer or size.
fn bate_shown() -> bool {
    // SAFETY: plain call; the list is ours to release, which the wrapper does.
    let list = unsafe { CGWindowListCopyWindowInfo(1, 0) };
    if list.is_null() {
        return true;
    }
    // SAFETY: the copy is ours (create rule).
    let list = unsafe { CFType::wrap_under_create_rule(list as CFTypeRef) };
    // SAFETY: `list` is a CFArray, which that call returns.
    let count = unsafe { CFArrayGetCount(list.as_CFTypeRef().cast()) };
    let mut programs = HashMap::new();
    (0..count).any(|i| {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        let Some(owner) = string(get(entry, "kCGWindowOwnerName")) else {
            return false;
        };
        let pid = int(get(entry, "kCGWindowOwnerPID")).unwrap_or(0) as i32;
        let (exe, bundle_id) = program(pid, &mut programs);
        let bate = is_bate(pid, &owner, bundle_id.as_deref(), exe.as_deref());
        let layer = int(get(entry, "kCGWindowLayer")).unwrap_or(0);
        let height = get(entry, "kCGWindowBounds")
            .and_then(|bounds| float(get(bounds.as_CFTypeRef(), "Height")))
            .unwrap_or(f64::MAX);
        blocks_capture(bate, layer, height)
    })
}

/// The windows on screen that are not Bate's or denylisted, one to a line: `id`, app and title,
/// with tabs between.
pub fn windows_list(wins: &[Win], denylist: &Denylist) -> String {
    wins.iter()
        .filter(|w| check_window_allowed(w, denylist).is_ok())
        .map(|w| format!("{}\t{}\t{}\n", w.id, clip(&w.owner), clip(&w.title)))
        .collect()
}

/// A field of another app, as far as putting text into it needs to know it: a trait, so that a
/// test puts a made-up one in the place of the accessibility API's.
trait Field {
    fn is(&self, other: &Self) -> bool;
    fn is_password(&self) -> bool;
    /// Whether the app lets its selected text be set.
    fn takes_text(&self) -> bool;
    fn selected(&self) -> Option<String>;
    /// Where the cursor or the selection is, and how long the whole text is.
    fn place(&self) -> Place;
    /// The character before the cursor or the selection.
    fn before(&self) -> Option<char>;
    fn put(&self, text: &str) -> Result<(), String>;
}

type Place = (Option<(isize, isize)>, Option<String>);

/// The last character of a text that may have been cut in the middle of one, which
/// `CFString::to_string` panics on: none when half of it is missing.
fn last_char(text: &CFString) -> Option<char> {
    let length = text.char_len();
    let mut units = vec![0; length as usize];
    // SAFETY: a valid string, its whole range, and room for that many units.
    unsafe {
        CFStringGetCharacters(
            text.as_concrete_TypeRef(),
            CFRange::init(0, length),
            units.as_mut_ptr(),
        );
    }
    char::decode_utf16(units).last()?.ok()
}

impl Field for CFType {
    fn is(&self, other: &CFType) -> bool {
        self == other
    }

    fn is_password(&self) -> bool {
        text(self, "AXSubrole").as_deref() == Some("AXSecureTextField")
    }

    fn takes_text(&self) -> bool {
        let name = CFString::new("AXSelectedText");
        let mut settable = 0;
        // SAFETY: valid element and name, and an out-pointer to one `Boolean`.
        let error = unsafe {
            AXUIElementIsAttributeSettable(
                self.as_CFTypeRef(),
                name.as_concrete_TypeRef().cast(),
                &mut settable,
            )
        };
        error == 0 && settable != 0
    }

    fn selected(&self) -> Option<String> {
        text(self, "AXSelectedText")
    }

    fn place(&self) -> Place {
        (
            ax_range(self, "AXSelectedTextRange"),
            text(self, "AXNumberOfCharacters"),
        )
    }

    fn before(&self) -> Option<char> {
        let (start, _) = ax_range(self, "AXSelectedTextRange")?;
        if start < 1 {
            return None;
        }
        // Two units of UTF-16: an emoji before the cursor is a pair of them.
        let units = start.min(2);
        let range = [start - units, units];
        let name = CFString::new("AXStringForRange");
        let mut value: Raw = null();
        // SAFETY: `range` is laid out as a `CFRange`, which is copied; the element, the name and
        // the made value are valid, and `value` is set only on success.
        let value = unsafe {
            let made = AXValueCreate(K_AX_VALUE_CFRANGE, (&raw const range).cast());
            if made.is_null() {
                return None;
            }
            let range = CFType::wrap_under_create_rule(made);
            let error = AXUIElementCopyParameterizedAttributeValue(
                self.as_CFTypeRef(),
                name.as_concrete_TypeRef().cast(),
                range.as_CFTypeRef(),
                &mut value,
            );
            (error == 0 && !value.is_null()).then(|| CFType::wrap_under_create_rule(value))
        };
        last_char(&value?.downcast::<CFString>()?)
    }

    fn put(&self, text: &str) -> Result<(), String> {
        set(self, "AXSelectedText", &CFString::new(text).as_CFType()).map_err(|e| {
            // It was asked, and may do it once it gets to it.
            if e == why(CANNOT_COMPLETE) {
                format!("{e} {MAYBE_PUT_IN}")
            } else {
                e
            }
        })
    }
}

/// What has the keys in the app in front.
struct Focus<F> {
    pid: i32,
    app: String,
    field: F,
}

/// What has the keys in the app in front of Bate's windows, if anything does. Refuses fail-closed
/// if that app or its window is denylisted. `look` gives the title of the window with the keys
/// and the element in it.
fn focus_with<F>(
    raw_wins: &[Win],
    denylist: &Denylist,
    look: impl FnOnce(&Win) -> (Option<String>, Option<F>),
) -> Result<Option<Focus<F>>, String> {
    let Some(front) = raw_wins.iter().find(|w| !w.is_bate()) else {
        return Ok(None);
    };
    check_window_allowed(front, denylist)?;
    let (title, field) = look(front);
    check_live_title_allowed(
        &front.owner,
        front.bundle_id.as_deref(),
        title.as_deref(),
        denylist,
    )?;
    Ok(field.map(|field| Focus {
        pid: front.pid,
        app: front.owner.clone(),
        field,
    }))
}

/// The title of the window with the keys in `win`'s app, and the element that has them.
fn focused_element(win: &Win) -> (Option<String>, Option<CFType>) {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(win.pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 2.0) };
    let title = attr(&app, "AXFocusedWindow").and_then(|w| text(&w, "AXTitle"));
    let field = attr(&app, "AXFocusedUIElement");
    if let Some(field) = &field {
        // SAFETY: valid element.
        unsafe { AXUIElementSetMessagingTimeout(field.as_CFTypeRef(), 2.0) };
    }
    (title, field)
}

/// A field that text may be put into, for `put_in`.
pub struct Kept<F = CFType> {
    focus: Focus<F>,
    /// The selected text that was read there and is to be replaced, and where it is: the same words
    /// can be selected in another place of the field. None puts the text at the cursor, as typing
    /// does.
    selected: Option<(String, Option<(isize, isize)>)>,
}

/// The text selected in the app in front of Bate's windows, or none (empty), and the field it is
/// in while it can be replaced. Never reads a password field.
pub fn selection(raw_wins: &[Win], denylist: &Denylist) -> Result<(String, Option<Kept>), String> {
    Ok(selection_of(focus_with(
        raw_wins,
        denylist,
        focused_element,
    )?))
}

fn selection_of<F: Field>(focus: Option<Focus<F>>) -> (String, Option<Kept<F>>) {
    let Some(focus) = focus.filter(|f| !f.field.is_password()) else {
        return (String::new(), None);
    };
    let selected = focus.field.selected().unwrap_or_default();
    let shown: String = selected.chars().take(proto::desktop::MAX_TEXT).collect();
    // What was cut is not known to who answers: to replace it all would lose the rest.
    // Nor is a picture or an attachment, which stands in the text as this one character.
    let whole =
        !selected.is_empty() && shown.len() == selected.len() && !selected.contains('\u{FFFC}');
    let kept = (whole && focus.field.takes_text()).then(|| Kept {
        selected: Some((selected, focus.field.place().0)),
        focus,
    });
    (shown, kept)
}

/// The field at whose cursor the person is: of the app in front, which has the keys. None where
/// text cannot be put, and while that app is Bate. Refused when the app in front is not `pid` any
/// more, or after `until`. Nothing in it is read.
pub fn field(
    pid: i32,
    until: u64,
    raw_wins: &[Win],
    denylist: &Denylist,
) -> Result<Option<Kept>, String> {
    let focus = typed_into(raw_wins, denylist)?;
    field_of(focus, pid, || in_time(until))
}

/// Whether `until` (milliseconds of the Unix clock) is not over.
fn in_time(until: u64) -> bool {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .is_ok_and(|now| now.as_millis() as u64 <= until)
}

/// [`focus_with`], only if nothing else takes what the person types: a window of Bate's, or
/// another app's panel over the app in front.
fn typed_into(raw_wins: &[Win], denylist: &Denylist) -> Result<Option<Focus<CFType>>, String> {
    if raw_wins.first().is_some_and(Win::is_bate) {
        return Ok(None);
    }
    let focus = focus_with(raw_wins, denylist, focused_element)?;
    Ok(focus.filter(|f| focused_pid().is_none_or(|pid| pid == f.pid)))
}

fn field_of<F: Field>(
    focus: Option<Focus<F>>,
    pid: i32,
    in_time: impl Fn() -> bool,
) -> Result<Option<Kept<F>>, String> {
    match focus {
        Some(f) if f.pid != pid => Err(NO_CURSOR_IN_TIME.into()),
        Some(f) if f.field.is_password() => {
            Err("Bate does not dictate into a password field.".into())
        }
        _ if !in_time() => Err(NO_CURSOR_IN_TIME.into()),
        Some(focus) if focus.field.takes_text() => Ok(Some(Kept {
            focus,
            selected: None,
        })),
        _ => Ok(None),
    }
}

/// Puts `text` in the place of the selected text `kept` was read from, or at its cursor, if the
/// same field of the same app still has the keys and the text that was read is still selected there. Not begun
/// after `until`.
pub fn put_in(
    kept: &Kept,
    text: &str,
    until: u64,
    raw_wins: &[Win],
    denylist: &Denylist,
) -> Result<(), String> {
    let now = if kept.selected.is_some() {
        // Quick Ask's panel has the keys, over the app it was opened from.
        focus_with(raw_wins, denylist, focused_element)?
    } else {
        typed_into(raw_wins, denylist)?
    };
    put_in_with(kept, text, now, || in_time(until))
}

fn put_in_with<F: Field>(
    kept: &Kept<F>,
    text: &str,
    now: Option<Focus<F>>,
    in_time: impl FnOnce() -> bool,
) -> Result<(), String> {
    let app = clip(&kept.focus.app);
    let Some(now) = now.filter(|now| now.pid == kept.focus.pid) else {
        return Err(format!(
            "{app} is not in front any more: nothing was changed."
        ));
    };
    if !now.field.is(&kept.focus.field) {
        return Err(format!(
            "The cursor is in another field of {app} now: nothing was changed."
        ));
    }
    if now.field.is_password() {
        return Err("Nothing is put into a password field.".into());
    }
    if !now.field.takes_text() {
        return Err(format!("{app} does not let text be put there."));
    }
    let was = (now.field.selected(), now.field.place());
    let text = match &kept.selected {
        Some((old, range)) => {
            if was.0.as_ref() != Some(old) || was.1.0 != *range {
                return Err(format!(
                    "Other text is selected in {app} now: nothing was changed."
                ));
            }
            // The white space at its ends was not shown: the text beside it stays as far away as
            // it was.
            let start = old.len() - old.trim_start().len();
            let end = old.trim_end().len().max(start);
            let text = format!("{}{}{}", &old[..start], text.trim(), &old[end..]);
            if text == *old {
                return Ok(());
            }
            text
        }
        // As typing does; after a word comes a space, in a script that has them.
        None => {
            let word = |c: char| !c.is_whitespace() && !"([{“‘«\"'/-".contains(c) && !unspaced(c);
            let follows = now.field.before().is_some_and(word);
            let space = follows && text.starts_with(|c: char| c.is_alphanumeric() && !unspaced(c));
            format!("{}{text}", if space { " " } else { "" })
        }
    };
    if !in_time() {
        return Err("Bate Helper was busy for too long: nothing was changed.".into());
    }
    now.field.put(&text)?;
    // Some apps answer that they did it, and do nothing. Only what was read and is another says
    // that it went in: a read that failed says nothing.
    let end = Instant::now() + Duration::from_secs(1);
    if settled(|| {
        if differs(&now.field.selected(), &was.0) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        let (range, length) = now.field.place();
        differs(&range, &was.1.0) || differs(&length, &was.1.1)
    }) {
        return Ok(());
    }
    Err(format!("{app} shows no change. {MAYBE_PUT_IN}"))
}

/// A character of a script that is written with no space between words: Thai and Lao, Burmese,
/// Khmer, Chinese and Japanese, with their punctuation.
fn unspaced(c: char) -> bool {
    matches!(
        c,
        '\u{0E00}'..='\u{0EFF}'
            | '\u{1000}'..='\u{109F}'
            | '\u{1780}'..='\u{17FF}'
            | '\u{2E80}'..='\u{312F}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FF9F}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

fn differs<T: PartialEq>(now: &Option<T>, before: &Option<T>) -> bool {
    matches!((now, before), (Some(now), Some(before)) if now != before)
}

/// Takes `image` (which it releases) as a PNG.
fn encode(image: Raw) -> Result<Vec<u8>, String> {
    let png = CFString::new("public.png");
    // SAFETY: the data, type, image and destination are valid for each call; all are released.
    let bytes = unsafe {
        let data = CFDataCreateMutable(null(), 0);
        let target =
            CGImageDestinationCreateWithData(data, png.as_concrete_TypeRef().cast(), 1, null());
        let done = !target.is_null() && {
            CGImageDestinationAddImage(target, image, null());
            CGImageDestinationFinalize(target)
        };
        let bytes = done.then(|| {
            std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize)
                .to_vec()
        });
        if !target.is_null() {
            CFRelease(target);
        }
        CFRelease(data.cast());
        CFRelease(image);
        bytes
    };
    bytes.ok_or_else(|| "Could not encode the picture.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_an_emoji_before_the_cursor_is_read_as_no_character() {
        let cut = |units: &[u16]| {
            // SAFETY: the units are copied, and the string made is owned here.
            let text = unsafe {
                CFString::wrap_under_create_rule(
                    core_foundation_sys::string::CFStringCreateWithCharacters(
                        null(),
                        units.as_ptr(),
                        units.len() as CFIndex,
                    ),
                )
            };
            last_char(&text)
        };
        assert_eq!(cut(&[0xDE00]), None);
        assert_eq!(cut(&[0xD83D]), None);
        assert_eq!(cut(&[0xD83D, 0xDE00]), Some('\u{1F600}'));
        assert_eq!(cut(&[0xDE00, 0x61]), Some('a'));
        assert_eq!(cut(&[]), None);
    }

    fn win(id: u32, owner: &str, title: &str) -> Win {
        Win {
            id,
            pid: 1,
            owner: owner.into(),
            bundle_id: None,
            exe: None,
            title: title.into(),
            width: 500,
            height: 400,
            layer: 0,
            x: 0.0,
            y: 0.0,
        }
    }

    fn win_with_bundle(id: u32, owner: &str, bundle: &str, title: &str) -> Win {
        Win {
            id,
            pid: 1,
            owner: owner.into(),
            bundle_id: Some(bundle.into()),
            exe: None,
            title: title.into(),
            width: 500,
            height: 400,
            layer: 0,
            x: 0.0,
            y: 0.0,
        }
    }

    #[test]
    fn an_event_reaches_the_frontmost_window_holding_its_point_and_not_its_far_edge() {
        let front = Win {
            x: 100.0,
            y: 100.0,
            ..win(1, "Bate", "")
        };
        let back = win(2, "Notes", "");
        let wins = [front, back];
        let at = |x, y| window_at(&wins, CGPoint { x, y });
        assert_eq!(at(150.0, 150.0), Some(1), "covered by the window in front");
        assert_eq!(at(50.0, 50.0), Some(2));
        assert_eq!(at(499.5, 99.0), Some(2));
        assert_eq!(
            at(500.0, 50.0),
            None,
            "the far edge belongs to the next thing"
        );
        assert_eq!(at(700.0, 700.0), None);
    }

    #[test]
    fn a_part_of_the_screen_over_a_protected_or_unknown_window_is_refused() {
        let at = |id, owner: &str, title: &str, x: f64| Listed {
            win: win(id, owner, title),
            numbered: true,
            place: Some(Area {
                x,
                y: -900.0,
                width: 500.0,
                height: 400.0,
            }),
            alpha: 1.0,
        };
        let (bate, notes) = (at(1, "Bate", "", 0.0), at(2, "Notes", "", 0.0));
        let safe = at(3, "1Password", "", 500.0);
        let bank = at(4, "Safari", "Online Banking", 1000.0);
        let on_screen = [bate, notes, safe, bank];
        let dl = Denylist::new();
        let drawn = |x: f64, width: f64| Area {
            x,
            y: -700.0,
            width,
            height: 50.0,
        };
        let refused = |area: Area, on_screen: &[Listed]| {
            may_be_in(&area, on_screen, &dl).expect_err("it is refused")
        };
        // Beside them, up to the very edge, they are only left out. So is Bate.
        assert_eq!(may_be_in(&drawn(10.0, 490.0), &on_screen, &dl), Ok(vec![2]));
        assert!(refused(drawn(10.0, 491.0), &on_screen).contains("1Password"));
        assert!(refused(drawn(1100.0, 50.0), &on_screen).contains("Safari"));
        // Also under another window: it may be seen through.
        let over = [at(5, "Notes", "", 500.0), at(3, "1Password", "", 500.0)];
        assert!(refused(drawn(600.0, 50.0), &over).contains("1Password"));

        let nobodys = [at(6, "", "", 0.0)];
        assert!(refused(drawn(10.0, 50.0), &nobodys).contains("cannot tell"));
        assert_eq!(may_be_in(&drawn(600.0, 50.0), &nobodys, &dl), Ok(vec![6]));
        let mut nowhere = at(7, "Notes", "", 0.0);
        nowhere.place = None;
        assert!(refused(drawn(600.0, 50.0), &[nowhere]).contains("cannot tell"));
    }

    #[test]
    fn only_bates_own_windows_block_a_capture_and_its_status_item_does_not() {
        assert!(!blocks_capture(true, STATUS_LAYER, 24.0), "the status item");
        assert!(
            !blocks_capture(true, STATUS_LAYER, 37.0),
            "on a notched display"
        );
        assert!(blocks_capture(true, 0, 24.0), "a window");
        assert!(blocks_capture(true, 0, 700.0));
        assert!(
            blocks_capture(true, STATUS_LAYER, 340.0),
            "the Quick Ask panel"
        );
        assert!(blocks_capture(true, 3, 200.0), "a floating panel");
        assert!(!blocks_capture(false, 0, 700.0));
        assert!(!blocks_capture(false, STATUS_LAYER, 24.0));
    }

    #[test]
    fn bate_is_known_by_bundle_program_or_pid_and_not_by_a_name_that_only_contains_it() {
        let is = |owner, bundle, exe: &str| {
            is_bate(1, owner, bundle, (!exe.is_empty()).then(|| Path::new(exe)))
        };
        assert!(is("Trial", Some("com.oursnever.bate"), ""));
        assert!(is("Trial", Some("com.oursnever.bate.helper"), ""));
        assert!(is("Trial", Some("Com.Oursnever.Bate-trial"), ""));
        assert!(is("Trial", None, "/tmp/Trial.app/Contents/MacOS/bate"));
        assert!(is("Trial", None, "/tmp/target/debug/bate-helper"));
        assert!(is("Bate Helper", None, ""));
        assert!(is_bate(std::process::id() as i32, "x", None, None));
        assert!(!is("Notes", Some("com.apple.Notes"), "/a/Notes"));
        assert!(!is("Rebate", Some("com.example.rebate"), "/a/rebate"));
        assert!(!is("Bate Calc", Some("com.oursnever.batecalc"), "/a/bated"));

        // A dev window is `native` only beside the service.
        let dir = std::env::temp_dir().join(format!("bate-dev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let native = dir.join("native");
        let alone = is_bate(1, "native", None, Some(&native));
        std::fs::write(dir.join("appd"), "").unwrap();
        let beside = is_bate(1, "native", None, Some(&native));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!alone && beside);
    }

    #[test]
    fn a_trial_copy_of_bate_is_refused_as_a_target_and_left_out_of_the_lists() {
        let dl = Denylist::new();
        let wins = [
            win_with_bundle(1, "Bate Trial", "com.oursnever.bate", "Trial"),
            win(2, "Rebate", "Sheet"),
        ];
        for (app, window) in [("Bate", None), ("bate helper", None), ("Bate Trial", None)]
            .into_iter()
            .chain([("Bate Trial", Some(1))])
        {
            assert_eq!(
                find_target(&wins, app, window, &dl).unwrap_err(),
                BATE_WINDOW_ERROR
            );
        }
        assert_eq!(find_target(&wins, "Rebate", None, &dl).unwrap().id, 2);
        let missing = find_target(&wins, "Notes", None, &dl).unwrap_err();
        for list in [apps_text(&wins, &dl), windows_list(&wins, &dl), missing] {
            assert!(list.contains("Rebate") && !list.contains("Trial"), "{list}");
        }
        assert_eq!(filter_windows(wins.to_vec(), &dl).len(), 1);
    }

    #[test]
    fn a_point_is_refused_where_bate_or_a_notification_lies_over_the_named_window() {
        let panel = Win {
            x: 100.0,
            y: 100.0,
            width: 100,
            height: 100,
            layer: 3,
            ..win(1, "Bate", "Quick Ask")
        };
        let notes = Win {
            pid: 7,
            ..win(2, "Notes", "")
        };
        let on = CGPoint { x: 150.0, y: 150.0 };
        let off = CGPoint { x: 50.0, y: 50.0 };
        let ours = |wins: &[Win], point| free_of_bate(wins, &notes, point, |_| None);
        let over = [panel.clone(), notes.clone()];
        assert_eq!(ours(&over, on).unwrap_err(), BATE_WINDOW_ERROR);
        assert!(ours(&over, off).is_ok(), "the panel is elsewhere");
        assert!(
            ours(&[notes.clone(), panel], on).is_ok(),
            "Bate is underneath"
        );

        // A banner's window covers the screen: the point is the named app's, the banner's, or
        // nobody can say.
        let banner = win_with_bundle(3, "Notification Center", NOTIFICATIONS_ID, "");
        let shown = [banner, notes.clone()];
        let at = |owner: Option<i32>| free_of_bate(&shown, &notes, on, |_| owner);
        assert!(at(Some(7)).is_ok() && at(Some(8)).is_ok());
        assert!(at(Some(1)).is_err() && at(None).is_err());
        assert!(free_of_bate(std::slice::from_ref(&notes), &notes, on, |_| None).is_ok());
    }

    #[test]
    fn keys_go_only_when_the_target_app_has_the_focus_and_no_other_apps_panel_covers_it() {
        let at = |id, pid, layer, x| Win {
            pid,
            layer,
            x,
            ..win(id, "", "")
        };
        let target = at(1, 10, 0, 0.0);
        let behind = at(2, 20, 0, 0.0);
        assert!(keys_reach(&[at(1, 10, 0, 0.0), behind], Some(10), &target));

        let alone = [at(1, 10, 0, 0.0)];
        assert!(
            !keys_reach(&alone, Some(20), &target),
            "another app has the focus"
        );
        assert!(!keys_reach(&alone, None, &target), "the focus is unknown");
        assert!(!keys_reach(&[at(2, 20, 0, 0.0)], Some(10), &target), "gone");

        let in_front = |w: Win| [w, at(1, 10, 0, 0.0)];
        assert!(
            !keys_reach(&in_front(at(3, 10, 0, 0.0)), Some(10), &target),
            "another window of the app is in front"
        );
        assert!(
            !keys_reach(&in_front(at(4, 30, 8, 100.0)), Some(10), &target),
            "another app's prompt covers it"
        );
        assert!(
            keys_reach(&in_front(at(4, 30, 8, 600.0)), Some(10), &target),
            "another app's panel is beside it"
        );
        assert!(
            keys_reach(&in_front(at(5, 10, 3, 100.0)), Some(10), &target),
            "a panel of the app itself"
        );
        assert!(
            keys_reach(&in_front(at(6, 40, 27, 0.0)), Some(10), &target),
            "a menu-bar overlay over the whole screen"
        );
    }

    #[test]
    fn denylist_filters_sensitive_windows_and_refuses_targeting_or_screen_capture() {
        let dl = Denylist::new();
        let mixed = vec![
            win_with_bundle(1, "1Password", "com.1password.1password", "Vault"),
            win_with_bundle(2, "Keychain Access", "com.apple.keychainaccess", "login"),
            win_with_bundle(3, "Passwords", "com.apple.Passwords", "All"),
            win_with_bundle(4, "Bitwarden", "com.bitwarden.desktop", "Vault"),
            win_with_bundle(5, "KeePassXC", "org.keepassxc.keepassxc", "db.kdbx"),
            win_with_bundle(6, "Dashlane", "com.dashlane.Dashlane", "Vault"),
            win_with_bundle(7, "LastPass", "com.lastpass.LastPass", "Vault"),
            win_with_bundle(
                8,
                "SecurityAgent",
                "com.apple.SecurityAgent",
                "Authenticate",
            ),
            win_with_bundle(9, "Safari", "com.apple.Safari", "Chase - Sign in"),
            win_with_bundle(
                10,
                "Safari",
                "com.apple.Safari",
                "Rust Standard Library Docs",
            ),
            win_with_bundle(11, "Finder", "com.apple.finder", "Downloads"),
            win_with_bundle(12, "Terminal", "com.apple.Terminal", "zsh"),
            win_with_bundle(13, "Xcode", "com.apple.dt.Xcode", "App.xcodeproj"),
        ];

        // windows() filtering removes every sensitive window, leaving ordinary apps intact.
        let filtered = filter_windows(mixed.clone(), &dl);
        let ids: Vec<u32> = filtered.iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![10, 11, 12, 13]);

        // windows_list and apps_text never expose denylisted windows.
        let listed = windows_list(&mixed, &dl);
        assert!(listed.contains("Rust Standard Library Docs"));
        assert!(!listed.contains("1Password"));
        assert!(!listed.contains("Chase - Sign in"));
        assert!(!listed.contains("SecurityAgent"));

        let apps = apps_text(&mixed, &dl);
        assert!(apps.contains("Finder"));
        assert!(apps.contains("Terminal"));
        assert!(apps.contains("Xcode"));
        assert!(!apps.contains("1Password"));
        assert!(!apps.contains("Keychain Access"));
        assert!(!apps.contains("Chase - Sign in"));

        // find_target refuses every password manager, SecurityAgent, and banking window fail-closed.
        for sensitive_app in [
            "1Password",
            "Keychain Access",
            "Passwords",
            "Bitwarden",
            "KeePassXC",
            "Dashlane",
            "LastPass",
            "SecurityAgent",
        ] {
            assert_eq!(
                find_target(&mixed, sensitive_app, None, &dl).unwrap_err(),
                SENSITIVE_APP_ERROR,
                "find_target must refuse {sensitive_app}"
            );
        }
        // Safari's banking window is refused, while its docs window is allowed.
        assert_eq!(
            find_target(&mixed, "Safari", Some(9), &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );
        assert_eq!(find_target(&mixed, "Safari", Some(10), &dl).unwrap().id, 10);

        // look(), screenshot(), type_text(), press(), set_value(), selection() refuse sensitive targets.
        let banking = &mixed[8];
        assert_eq!(look(banking, &dl).err().unwrap(), SENSITIVE_APP_ERROR);
        assert_eq!(screenshot(banking, &dl).unwrap_err(), SENSITIVE_APP_ERROR);
        assert_eq!(
            type_text(banking, None, "abc", &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );
        let sensitive_tree = Tree {
            pid: 1,
            window: 9,
            owner: "Safari".into(),
            bundle_id: Some("com.apple.Safari".into()),
            title: "Chase - Sign in".into(),
            elements: Vec::new(),
        };
        assert_eq!(
            press(&sensitive_tree, 1, &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );
        assert_eq!(
            set_value(&sensitive_tree, 1, "x", &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        // Frontmost window is 1Password -> selection refuses fail-closed rather than reading behind it.
        assert_eq!(selection(&mixed, &dl).err().unwrap(), SENSITIVE_APP_ERROR);

        // Whole-screen capture check refuses if ANY visible sensitive window is present.
        assert_eq!(
            check_screen_allowed(&mixed, &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );
        // Once only ordinary windows remain on screen, screen capture is allowed.
        assert!(check_screen_allowed(&filtered, &dl).is_ok());
    }

    #[test]
    fn tree_byte_cap_truncates_giant_unicode_trees_safely() {
        let line = "[1] StaticText \"日本語🚀é\" = \"value\"\n";
        let giant = line.repeat(2_000);
        assert!(giant.len() > MAX_TREE_BYTES);
        let (bounded, truncated) = bound_tree_output(&giant, MAX_TREE_BYTES, false);
        assert!(truncated);
        assert!(bounded.len() <= MAX_TREE_BYTES);
        assert!(bounded.ends_with(TRUNCATED_MARKER));
        assert!(std::str::from_utf8(bounded.as_bytes()).is_ok());
    }

    #[test]
    fn mutating_actions_recheck_live_ax_title_when_screen_recording_is_denied() {
        let dl = Denylist::with_extras(["title:Payroll Admin"]);
        // Screen Recording denied => kCGWindowName is empty.
        let safari_win = win_with_bundle(10, "Safari", "com.apple.Safari", "");
        // Previously looked while on a benign docs page.
        let cached_tree = Tree {
            pid: safari_win.pid,
            window: safari_win.id,
            owner: safari_win.owner.clone(),
            bundle_id: safari_win.bundle_id.clone(),
            title: "Rust Standard Library Docs".into(),
            elements: vec![CFString::new("stub").as_CFType()],
        };

        // User navigated the already-looked browser window to a banking page before press/set_value/type_text.
        assert_eq!(
            press_with(
                &cached_tree,
                1,
                &dl,
                || Some("Chase - Sign in".into()),
                |_| panic!("press must refuse before performing AXPress"),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        assert_eq!(
            set_value_with(
                &cached_tree,
                1,
                "4111",
                &dl,
                || Some("Online Banking - Wells Fargo".into()),
                |_, _| panic!("set_value must refuse before writing AXValue"),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        assert_eq!(
            type_text_with(
                &safari_win,
                Some((&cached_tree, 1)),
                "secret",
                &dl,
                |_, _| vec!["Chase - Sign in".into()],
                |_| panic!("type_text must refuse before focusing element"),
                |_, _| panic!("type_text must refuse before posting key events"),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        assert_eq!(
            type_text_with(
                &safari_win,
                None,
                "secret",
                &dl,
                |_, _| vec!["Payroll Admin - Q4".into()],
                |_| panic!("no focus expected"),
                |_, _| panic!("type_text without tree must refuse before posting key events"),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        // When the live AXTitle stays benign, all three mutating actions execute normally.
        let mut pressed = false;
        assert_eq!(
            press_with(
                &cached_tree,
                1,
                &dl,
                || Some("Rust Standard Library Docs".into()),
                |_| {
                    pressed = true;
                    Ok(())
                },
            )
            .unwrap(),
            "Pressed element 1."
        );
        assert!(pressed);

        let mut written = String::new();
        assert_eq!(
            set_value_with(
                &cached_tree,
                1,
                "hello",
                &dl,
                || Some("Rust Standard Library Docs".into()),
                |_, value| {
                    written = value.to_owned();
                    Ok(())
                },
            )
            .unwrap(),
            "Set element 1."
        );
        assert_eq!(written, "hello");

        let mut focused = false;
        let mut typed = String::new();
        assert_eq!(
            type_text_with(
                &safari_win,
                Some((&cached_tree, 1)),
                "hello",
                &dl,
                |_, _| vec!["Rust Standard Library Docs".into()],
                |_| {
                    focused = true;
                    Ok(())
                },
                |_, text| typed = text.to_owned(),
            )
            .unwrap(),
            "Typed 5 characters."
        );
        assert!(focused);
        assert_eq!(typed, "hello");
    }

    #[test]
    fn active_context_enforces_denylist_byte_caps_and_graceful_permission_fallback() {
        let dl = Denylist::with_extras(["CustomVault"]);
        let normal_wins = [
            win(1, "Bate", "Bate"),
            win_with_bundle(2, "Xcode", "com.apple.dt.Xcode", "MyApp.xcodeproj"),
        ];

        // Missing Accessibility returns a structured fallback without crashing or calling read_tree.
        let denied = active_context_with(
            &normal_wins,
            Permissions {
                accessibility: false,
                screen_recording: false,
            },
            &dl,
            |_, _, _| panic!("read_tree must not run when accessibility is denied"),
        )
        .unwrap();
        assert_eq!(denied.app.as_deref(), Some("Xcode"));
        assert_eq!(denied.bundle_id.as_deref(), Some("com.apple.dt.Xcode"));
        assert!(denied.ax_summary.is_empty());
        assert_eq!(
            denied.permission_missing.as_deref(),
            Some("accessibility, screen_recording")
        );
        assert!(
            denied
                .guidance
                .as_deref()
                .unwrap()
                .contains("Accessibility")
        );

        // Missing Screen Recording still reads AX summary and notes the missing permission.
        let no_screen = active_context_with(
            &normal_wins,
            Permissions {
                accessibility: true,
                screen_recording: false,
            },
            &dl,
            |_, _, _| Ok((Some("MyApp.xcodeproj".into()), "[1] Window\n".into(), false)),
        )
        .unwrap();
        assert_eq!(
            no_screen.permission_missing.as_deref(),
            Some("screen_recording")
        );
        assert_eq!(no_screen.ax_summary, "[1] Window\n");
        assert!(!no_screen.truncated);

        // Giant synthetic Unicode AX tree is strictly capped at MAX_CONTEXT_BYTES.
        let giant_tree = "  [99] StaticText \"こんにちは🚀é\"\n".repeat(1_000);
        assert!(giant_tree.len() > MAX_CONTEXT_BYTES);
        let bounded = active_context_with(
            &normal_wins,
            Permissions {
                accessibility: true,
                screen_recording: true,
            },
            &dl,
            |_, _, _| Ok((Some("MyApp.xcodeproj".into()), giant_tree, false)),
        )
        .unwrap();
        let json = bounded.to_bounded_json();
        assert!(json.len() <= MAX_CONTEXT_BYTES, "len={}", json.len());
        assert!(bounded.truncated);
        assert!(bounded.ax_summary.contains("[truncated]"));
        assert!(bounded.permission_missing.is_none());

        // Sensitive frontmost window is refused fail-closed even when Accessibility is denied.
        let sensitive_wins = [
            win(1, "Bate", "Quick Ask"),
            win_with_bundle(2, "CustomVault", "com.example.vault", "Secrets"),
            win_with_bundle(3, "TextEdit", "com.apple.TextEdit", "Notes"),
        ];
        assert_eq!(
            active_context_with(
                &sensitive_wins,
                Permissions {
                    accessibility: false,
                    screen_recording: false,
                },
                &dl,
                |_, _, _| panic!("must refuse before reading"),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        // Even when CGWindowName was empty (no Screen Recording), a live banking AXTitle is refused.
        let blank_title_safari = [win_with_bundle(2, "Safari", "com.apple.Safari", "")];
        assert_eq!(
            active_context_with(
                &blank_title_safari,
                Permissions {
                    accessibility: true,
                    screen_recording: false,
                },
                &dl,
                |_, _, _| Ok((
                    Some("Online Banking - Wells Fargo".into()),
                    "[1] Window".into(),
                    false
                )),
            )
            .unwrap_err(),
            SENSITIVE_APP_ERROR
        );
    }

    #[test]
    fn only_an_action_shown_from_the_latest_reading_of_its_window_gets_elements() {
        let tree = |window: u32, label: &str| Tree {
            pid: 1,
            window,
            owner: "Mail".into(),
            bundle_id: None,
            title: "Inbox".into(),
            elements: vec![CFString::new(label).as_CFType()],
        };
        let refused = |seen: &Readings, reading, window| {
            let got = seen.tree(reading, &win(window, "Mail", "Inbox"));
            got.err().is_some_and(|why| why == LOOK_AGAIN)
        };
        let mut seen = Readings::start();
        assert!(refused(&seen, None, 5));
        assert!(refused(&seen, Some(seen.latest()), 5));
        seen.keep(tree(5, "Next"));
        let shown = seen.latest();
        let inbox = win(5, "Mail", "Inbox");
        assert!(seen.tree(Some(shown), &inbox).is_ok());
        // No number, or another window than the one read.
        assert!(refused(&seen, None, 5));
        assert!(refused(&seen, Some(shown), 6));
        // The window is read again: element 1 may be another one now.
        seen.keep(tree(5, "Send"));
        assert!(refused(&seen, Some(shown), 5));
        assert!(seen.tree(Some(seen.latest()), &inbox).is_ok());
    }

    /// A made-up field of `app`, which keeps what is put into it.
    #[derive(Clone)]
    struct MadeUp {
        id: u32,
        selected: std::rc::Rc<std::cell::RefCell<String>>,
        password: bool,
        settable: bool,
        /// It answers that it took the text, and does nothing; then nothing in it can be read.
        deaf: bool,
        gone: std::rc::Rc<std::cell::Cell<bool>>,
        start: isize,
        before: Option<char>,
    }

    impl MadeUp {
        fn holding(selected: &str) -> MadeUp {
            MadeUp {
                id: 1,
                selected: std::rc::Rc::new(std::cell::RefCell::new(selected.into())),
                password: false,
                settable: true,
                deaf: false,
                gone: Default::default(),
                start: 0,
                before: None,
            }
        }

        fn focused(&self, pid: i32) -> Option<Focus<MadeUp>> {
            Some(Focus {
                pid,
                app: "Notes".into(),
                field: self.clone(),
            })
        }

        fn now(&self) -> String {
            self.selected.borrow().clone()
        }
    }

    impl Field for MadeUp {
        fn is(&self, other: &MadeUp) -> bool {
            self.id == other.id
        }
        fn is_password(&self) -> bool {
            self.password
        }
        fn takes_text(&self) -> bool {
            self.settable
        }
        fn selected(&self) -> Option<String> {
            (!self.gone.get()).then(|| self.now())
        }
        fn place(&self) -> Place {
            let range = (self.start, self.now().len() as isize);
            ((!self.gone.get()).then_some(range), None)
        }
        fn before(&self) -> Option<char> {
            self.before
        }
        fn put(&self, text: &str) -> Result<(), String> {
            if !self.deaf {
                *self.selected.borrow_mut() = text.into();
            }
            self.gone.set(self.deaf);
            Ok(())
        }
    }

    #[test]
    fn a_selection_is_replaced_only_where_it_was_read_and_while_it_is_the_same() {
        let field = MadeUp::holding("  old words\n");
        let (read, kept) = selection_of(field.focused(1));
        let kept = kept.unwrap();
        assert_eq!(read, "  old words\n");

        // Another app in front, another field, another text, a field that became a password's.
        let other = MadeUp {
            id: 2,
            ..field.clone()
        };
        let secret = MadeUp {
            password: true,
            ..field.clone()
        };
        // The same words, further on.
        let elsewhere = MadeUp {
            start: 40,
            ..field.clone()
        };
        for now in [
            None,
            field.focused(2),
            other.focused(1),
            secret.focused(1),
            elsewhere.focused(1),
        ] {
            assert!(put_in_with(&kept, "new", now, || true).is_err());
        }
        *field.selected.borrow_mut() = "other words".into();
        assert!(put_in_with(&kept, "new", field.focused(1), || true).is_err());
        assert_eq!(field.now(), "other words");

        // The service gave up before it was this call's turn.
        *field.selected.borrow_mut() = "  old words\n".into();
        assert!(put_in_with(&kept, "new", field.focused(1), || false).is_err());
        assert_eq!(field.now(), "  old words\n");

        // In time: the white space round it stays.
        put_in_with(&kept, "new words", field.focused(1), || true).unwrap();
        assert_eq!(field.now(), "  new words\n");

        // An app that says yes, does nothing and then cannot be read is not taken at its word.
        let deaf = MadeUp {
            deaf: true,
            ..MadeUp::holding("old")
        };
        let (_, kept) = selection_of(deaf.focused(1));
        assert!(put_in_with(&kept.unwrap(), "new", deaf.focused(1), || true).is_err());
    }

    #[test]
    fn a_password_a_cut_selection_and_a_field_that_cannot_be_set_are_not_offered_for_replacing() {
        let secret = MadeUp {
            password: true,
            ..MadeUp::holding("hidden")
        };
        let (read, kept) = selection_of(secret.focused(1));
        assert!(read.is_empty() && kept.is_none());

        let most = proto::desktop::MAX_TEXT;
        for (length, whole) in [(most, true), (most + 1, false)] {
            let (read, kept) = selection_of(MadeUp::holding(&"é".repeat(length)).focused(1));
            assert_eq!(read.chars().count(), most);
            assert_eq!(kept.is_some(), whole);
        }

        // A picture in the text would be lost.
        let (_, kept) = selection_of(MadeUp::holding("a \u{FFFC} b").focused(1));
        assert!(kept.is_none());

        let fixed = MadeUp {
            settable: false,
            ..MadeUp::holding("a page")
        };
        let (read, kept) = selection_of(fixed.focused(1));
        assert!(read == "a page" && kept.is_none());
    }

    #[test]
    fn dictated_words_go_to_the_cursor_of_the_same_field_and_never_into_a_password() {
        let field = MadeUp::holding("");
        let kept = field_of(field.focused(1), 1, || true).unwrap().unwrap();
        let other = MadeUp {
            id: 2,
            ..field.clone()
        };
        let secret = MadeUp {
            password: true,
            ..field.clone()
        };
        assert!(field_of(secret.focused(1), 1, || true).is_err());
        for now in [None, field.focused(2), other.focused(1), secret.focused(1)] {
            assert!(put_in_with(&kept, "hello", now, || true).is_err());
        }
        assert_eq!(field.now(), "", "nothing was put anywhere");
        put_in_with(&kept, "hello", field.focused(1), || true).unwrap();
        assert_eq!(field.now(), "hello");

        // After a word there is a space, but not where the script has none.
        for (before, text, now) in [
            ('o', "world", " world"),
            ('好', "世界", "世界"),
            ('。', "world", "world"),
        ] {
            let after = MadeUp {
                before: Some(before),
                ..MadeUp::holding("")
            };
            let kept = field_of(after.focused(1), 1, || true).unwrap().unwrap();
            put_in_with(&kept, text, after.focused(1), || true).unwrap();
            assert_eq!(after.now(), now);
        }

        let fixed = MadeUp {
            settable: false,
            ..MadeUp::holding("")
        };
        assert!(field_of(fixed.focused(1), 1, || true).unwrap().is_none());
    }

    #[test]
    fn a_field_looked_for_after_the_app_changed_or_too_late_is_not_kept() {
        let field = MadeUp::holding("");
        // The key went down in app 1; the helper got to it when app 2 was in front.
        let other = field_of(field.focused(2), 1, || true);
        assert_eq!(other.err().unwrap(), NO_CURSOR_IN_TIME);
        // The same app, but the cursor may be in another of its fields by now.
        let late = field_of(field.focused(1), 1, || false);
        assert_eq!(late.err().unwrap(), NO_CURSOR_IN_TIME);
    }

    #[test]
    fn a_denylisted_app_or_window_gives_no_field_to_put_text_into() {
        let dl = Denylist::new();
        let focus = |win: Win, title: &str| {
            let title = Some(title.to_owned());
            focus_with(&[win], &dl, |_| (title, Some(MadeUp::holding("old"))))
        };
        assert!(focus(win(1, "Notes", ""), "Shopping").unwrap().is_some());
        for refused in [
            focus(win(1, "1Password", ""), "Vault"),
            focus(win(1, "Safari", ""), "Chase - Sign in"),
        ] {
            assert_eq!(refused.err().unwrap(), SENSITIVE_APP_ERROR);
        }
    }

    #[test]
    fn tree_element_zero_returns_error_instead_of_underflowing() {
        let tree = Tree {
            pid: 1,
            window: 1,
            owner: "TextEdit".into(),
            bundle_id: None,
            title: "Notes".into(),
            elements: vec![CFString::new("btn").as_CFType()],
        };
        assert!(tree.element(0).is_err());
        assert!(tree.element(1).is_ok());
        assert!(tree.element(2).is_err());
    }

    #[test]
    fn resolve_window_point_enforces_window_bounds() {
        let origin = CGPoint { x: 100.0, y: 200.0 };
        let size = CGSize {
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(
            resolve_window_point(origin, size, 0.0, 0.0).unwrap(),
            CGPoint { x: 100.0, y: 200.0 }
        );
        assert_eq!(
            resolve_window_point(origin, size, 120.5, 240.0).unwrap(),
            CGPoint { x: 220.5, y: 440.0 }
        );
        assert_eq!(
            resolve_window_point(origin, size, 799.5, 599.5).unwrap(),
            CGPoint { x: 899.5, y: 799.5 }
        );
        assert!(resolve_window_point(origin, size, 800.0, 10.0).is_err());
        assert!(resolve_window_point(origin, size, 10.0, 600.0).is_err());
        assert!(resolve_window_point(origin, size, -1.0, 10.0).is_err());
        assert!(resolve_window_point(origin, size, 10.0, -0.1).is_err());
        assert!(resolve_window_point(origin, size, 800.1, 10.0).is_err());
        assert!(resolve_window_point(origin, size, 10.0, 600.1).is_err());
        assert!(resolve_window_point(origin, size, f64::NAN, 10.0).is_err());
        assert!(
            resolve_window_point(
                origin,
                CGSize {
                    width: 0.0,
                    height: 600.0
                },
                0.0,
                0.0
            )
            .is_err()
        );
    }

    #[test]
    fn temp_capture_file_is_private_and_removed_on_drop() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let path = {
            let tmp = TempCaptureFile::create().unwrap();
            let path = tmp.path().to_path_buf();
            let meta = std::fs::metadata(&path).unwrap();
            assert!(meta.is_file());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            let dir = path.parent().unwrap();
            assert_eq!(
                fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            // The producer can replace the file with a looser mode.
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            path
        };
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }
}
