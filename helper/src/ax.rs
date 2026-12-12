//! What the helper does in other apps: lists their windows, reads a window's accessibility
//! tree, acts on its elements, posts keys, chords, menu actions, scrolls and clicks, and takes a
//! picture of one window. Most calls talk to macOS and need the user's permission; the pure
//! helpers (mapping, chunking, matching and bounds, `find`, `apps_text`, `windows_list`,
//! `screencapture_args`, `validate_png_bytes`) and the private capture temp file guard are
//! unit-tested directly.

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::array::{
    CFArrayCreate, CFArrayGetCount, CFArrayGetTypeID, CFArrayGetValueAtIndex,
};
use core_foundation_sys::base::{CFGetTypeID, CFIndex, CFRelease, CFTypeID};
use core_foundation_sys::data::{
    CFDataCreateMutable, CFDataGetBytePtr, CFDataGetLength, CFMutableDataRef,
};
use core_foundation_sys::dictionary::CFDictionaryGetValue;
use proto::desktop::Modifier;
use std::collections::HashSet;
use std::ffi::{OsString, c_void};
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read};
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
    fn AXUIElementCopyAttributeValue(element: Raw, attribute: Raw, value: *mut Raw) -> i32;
    fn AXUIElementSetAttributeValue(element: Raw, attribute: Raw, value: Raw) -> i32;
    fn AXUIElementPerformAction(element: Raw, action: Raw) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Raw, seconds: f32) -> i32;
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
pub struct Win {
    pub id: u32,
    pub pid: i32,
    pub owner: String,
    pub title: String,
    pub width: i64,
    pub height: i64,
    /// `kCGWindowLayer`: 0 for an app's own windows, higher for panels, menus and overlays.
    pub layer: i64,
    /// Top-left corner on the screen, in the coordinates mouse events use.
    pub x: f64,
    pub y: f64,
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

/// The windows on screen, front to back. shortcut: a minimised window or one on another Space
/// is not listed, nor is an app that has none; add them when a bot needs to reach those.
pub fn windows() -> Vec<Win> {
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
        wins.push(Win {
            id: id as u32,
            pid: pid as i32,
            owner,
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

/// The apps and their windows, as the bot reads them.
pub fn apps_text(wins: &[Win]) -> String {
    if wins.is_empty() {
        return "No app has a window on screen.".into();
    }
    let mut owners: Vec<&str> = Vec::new();
    for w in wins {
        if !owners.contains(&w.owner.as_str()) {
            owners.push(&w.owner);
        }
    }
    let mut out = String::new();
    for owner in owners {
        out.push_str(&format!("{}\n", clip(owner)));
        for w in wins.iter().filter(|w| w.owner == owner) {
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

/// The window the bot means: the app's `window`, or its front one.
pub fn find<'a>(wins: &'a [Win], app: &str, window: Option<u32>) -> Result<&'a Win, String> {
    let app = app.trim();
    let of_app: Vec<&Win> = wins
        .iter()
        .filter(|w| w.owner.to_lowercase() == app.to_lowercase())
        .collect();
    let Some(front) = of_app.first() else {
        let mut seen = HashSet::new();
        let owners: Vec<&str> = wins
            .iter()
            .map(|w| w.owner.as_str())
            .filter(|o| seen.insert(*o))
            .collect();
        return Err(format!(
            "No app named {app} has a window on screen. Apps that have: {}.",
            owners.join(", ")
        ));
    };
    match window {
        None => Ok(front),
        Some(id) => of_app.iter().find(|w| w.id == id).copied().ok_or_else(|| {
            let ids: Vec<String> = of_app.iter().map(|w| w.id.to_string()).collect();
            format!("{app} has no window {id}; its windows: {}.", ids.join(", "))
        }),
    }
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

fn why(error: i32) -> String {
    match error {
        -25211 => "Accessibility is not allowed for Bate Helper.".into(),
        -25202 | -25201 => "The element is gone: look again.".into(),
        -25204 => "The app did not answer.".into(),
        -25205 => "The element has no such attribute.".into(),
        -25206 => "The element cannot do that.".into(),
        n => format!("macOS refused (accessibility error {n})."),
    }
}

/// A window's elements as the last `look` numbered them, until the next one.
pub struct Tree {
    pub pid: i32,
    pub window: u32,
    elements: Vec<CFType>,
}

impl Tree {
    fn element(&self, number: u32) -> Result<&CFType, String> {
        number
            .checked_sub(1)
            .and_then(|i| self.elements.get(i as usize))
            .ok_or_else(|| format!("There is no element {number} in the window: look again."))
    }
}

fn app_element(pid: i32) -> CFType {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 5.0) };
    app
}

fn window_element(win: &Win) -> Result<CFType, String> {
    let app = app_element(win.pid);
    for window in children(&app, "AXWindows") {
        let mut id = 0u32;
        // SAFETY: valid element and out-pointer.
        let error = unsafe { _AXUIElementGetWindow(window.as_CFTypeRef(), &mut id) };
        if error == 0 && id == win.id {
            return Ok(window);
        }
    }
    Err(format!(
        "{} did not give window {} to read; it may have closed.",
        win.owner, win.id
    ))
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
/// False when it did not, so nothing is sent to whatever is in front instead.
fn settled(ready: impl Fn() -> bool) -> bool {
    for _ in 0..20 {
        if ready() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    ready()
}

/// The window an event at `point` lands on: the frontmost of `wins` (front to back) holding it.
fn window_at(wins: &[Win], point: CGPoint) -> Option<u32> {
    wins.iter()
        .find(|w| {
            (w.x..w.x + w.width as f64).contains(&point.x)
                && (w.y..w.y + w.height as f64).contains(&point.y)
        })
        .map(|w| w.id)
}

/// Refuses unless `win` is what an event at `point` reaches.
fn reaches(win: &Win, point: CGPoint) -> Result<(), String> {
    if settled(|| window_at(&windows(), point) == Some(win.id)) {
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

fn walk(element: &CFType, depth: usize, tree: &mut Tree, out: &mut String, until: Instant) {
    if tree.elements.len() >= MAX_ELEMENTS || depth > MAX_DEPTH || Instant::now() > until {
        return;
    }
    tree.elements.push(element.clone());
    let role = text(element, "AXRole").unwrap_or_default();
    let secret = text(element, "AXSubrole").as_deref() == Some("AXSecureTextField");
    let role = if secret {
        "password field"
    } else {
        role.strip_prefix("AX").unwrap_or(&role)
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
    out.push_str(&format!(
        "{}[{}] {role}",
        "  ".repeat(depth),
        tree.elements.len()
    ));
    if !label.is_empty() {
        out.push_str(&format!(" \"{label}\""));
    }
    if !value.is_empty() && value != label {
        out.push_str(&format!(" = \"{value}\""));
    }
    out.push('\n');
    for child in children(element, "AXChildren") {
        walk(&child, depth + 1, tree, out, until);
    }
}

/// Reads the window's tree: the text for the bot, and the elements it numbered.
pub fn look(win: &Win) -> Result<(String, Tree), String> {
    let root = window_element(win)?;
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(root.as_CFTypeRef(), 5.0) };
    let mut tree = Tree {
        pid: win.pid,
        window: win.id,
        elements: Vec::new(),
    };
    let mut out = format!(
        "{}: window {} \"{}\"\n",
        win.owner,
        win.id,
        clip(&win.title)
    );
    walk(&root, 0, &mut tree, &mut out, Instant::now() + READ_TIME);
    if tree.elements.len() >= MAX_ELEMENTS {
        out.push_str(&format!("[cut at {MAX_ELEMENTS} elements]\n"));
    }
    Ok((out, tree))
}

pub fn press(tree: &Tree, number: u32) -> Result<String, String> {
    let element = tree.element(number)?;
    let action = CFString::new("AXPress");
    // SAFETY: valid element and action name.
    let error = unsafe {
        AXUIElementPerformAction(element.as_CFTypeRef(), action.as_concrete_TypeRef().cast())
    };
    match error {
        0 => Ok(format!("Pressed element {number}.")),
        n => Err(why(n)),
    }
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

pub fn set_value(tree: &Tree, number: u32, value: &str) -> Result<String, String> {
    let element = tree.element(number)?;
    set(element, "AXValue", &CFString::new(value).as_CFType())?;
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

/// Types `text` into the element (focused first) or into what has the focus, posting paced chunks
/// of key events to the app's process so fast typing does not drop characters while the user's
/// front app and pointer stay where they are.
pub fn type_text(pid: i32, tree: Option<(&Tree, u32)>, text: &str) -> Result<String, String> {
    if let Some((tree, number)) = tree {
        set(
            tree.element(number)?,
            "AXFocused",
            &CFBoolean::true_value().as_CFType(),
        )?;
    }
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
pub fn key_chord(win: &Win, key: &str, modifiers: &[Modifier]) -> Result<String, String> {
    let code = key_code_for(key).ok_or_else(|| format!("Unsupported key `{key}`."))?;
    let flags = modifier_flags(modifiers);
    let _ = focus_window(win)?;
    if !settled(|| keys_reach(&every_layer(), focused_pid(), win)) {
        return Err(format!(
            "Window {} of {} did not get the keyboard focus, or another window covers it; nothing was sent.",
            win.id, win.owner
        ));
    }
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
pub fn menu(win: &Win, path: &[String]) -> Result<String, String> {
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
pub fn scroll(win: &Win, tree: Option<(&Tree, u32)>, dx: i32, dy: i32) -> Result<String, String> {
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
/// double-click at the corresponding screen point.
pub fn click(win: &Win, x: f64, y: f64, double: bool) -> Result<String, String> {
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

/// Arguments for `/usr/sbin/screencapture`: silent PNG written to `out_path`, capturing one
/// window (without shadow) when `window_id` is given or the main display otherwise.
pub fn screencapture_args(window_id: Option<u32>, out_path: &Path) -> Vec<OsString> {
    match window_id {
        Some(id) => vec![
            OsString::from("-x"),
            OsString::from("-o"),
            OsString::from("-t"),
            OsString::from("png"),
            OsString::from("-l"),
            OsString::from(id.to_string()),
            out_path.as_os_str().to_os_string(),
        ],
        None => vec![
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
fn capture_via_screencapture(window_id: Option<u32>) -> Result<Vec<u8>, String> {
    let tmp = TempCaptureFile::create()?;
    let mut child = Command::new(SCREENCAPTURE_PATH)
        .args(screencapture_args(window_id, tmp.path()))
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

/// A PNG of the window, even where other windows cover it.
pub fn screenshot(win: &Win) -> Result<Vec<u8>, String> {
    // Only this window (8), without its shadow (1).
    // SAFETY: plain call; the image is ours and `encode` releases it.
    let image = unsafe { CGWindowListCreateImage(null_rect(), 8, win.id, 1) };
    if image.is_null() {
        return capture_via_screencapture(Some(win.id))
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

/// A PNG of the main display, drawn from every window on screen but Bate's own: Quick Ask's
/// panel, which is up while it asks, is not in the picture.
pub fn screen() -> Result<Vec<u8>, String> {
    // On screen only (1): the desktop and the menu bar are listed too.
    // SAFETY: plain call; the list is ours (create rule).
    let list = unsafe { CGWindowListCopyWindowInfo(1, 0) };
    if list.is_null() {
        return Err("Could not list the windows.".into());
    }
    // SAFETY: the copy is ours (create rule).
    let list = unsafe { CFType::wrap_under_create_rule(list as CFTypeRef) };
    // SAFETY: `list` is a CFArray, which that call returns.
    let count = unsafe { CFArrayGetCount(list.as_CFTypeRef().cast()) };
    let mut ids = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        if string(get(entry, "kCGWindowOwnerName")).is_some_and(|owner| is_bate(&owner)) {
            continue;
        }
        if let Some(id) = int(get(entry, "kCGWindowNumber")).and_then(|n| u32::try_from(n).ok()) {
            ids.push(id);
        }
    }
    let Some(ids) = window_id_array(&ids) else {
        return Err("Could not list the windows.".into());
    };
    // SAFETY: plain calls; the array outlives the call, the image is ours and `encode` releases it.
    let image = unsafe {
        CGWindowListCreateImageFromArray(CGDisplayBounds(CGMainDisplayID()), ids.as_CFTypeRef(), 0)
    };
    if image.is_null() {
        // `screencapture` draws every window, Bate's too (a Quick Ask panel, a secret's
        // card): it is used only while none is on screen, before and after.
        if bate_shown() {
            return Err(
                "Could not take a picture of the screen while a Bate window is on it.".into(),
            );
        }
        let png = capture_via_screencapture(None)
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

/// Bate's own windows: the app, its Quick Ask panel.
fn is_bate(owner: &str) -> bool {
    owner.eq_ignore_ascii_case("bate")
}

/// `NSStatusWindowLevel`: the layer of a menu-bar status item, and of the Quick Ask panel.
const STATUS_LAYER: i64 = 25;
/// Taller than any menu bar: a status-layer window this low is a status item, not a panel.
const MENU_BAR_MAX_HEIGHT: f64 = 50.0;

/// Whether a window keeps `screencapture` from drawing the screen: one of Bate's, but not its
/// menu-bar status item, which shows only Bate's icon and is up as long as Bate runs. The Quick
/// Ask panel shares the status item's layer, so the window's height tells them apart.
fn blocks_capture(owner: &str, layer: i64, height: f64) -> bool {
    is_bate(owner) && !(layer == STATUS_LAYER && height <= MENU_BAR_MAX_HEIGHT)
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
    (0..count).any(|i| {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        let Some(owner) = string(get(entry, "kCGWindowOwnerName")) else {
            return false;
        };
        let layer = int(get(entry, "kCGWindowLayer")).unwrap_or(0);
        let height = get(entry, "kCGWindowBounds")
            .and_then(|bounds| float(get(bounds.as_CFTypeRef(), "Height")))
            .unwrap_or(f64::MAX);
        blocks_capture(&owner, layer, height)
    })
}

/// The windows on screen that are not Bate's, one to a line: `id`, app and title, with tabs between.
pub fn windows_list(wins: &[Win]) -> String {
    wins.iter()
        .filter(|w| !is_bate(&w.owner))
        .map(|w| format!("{}\t{}\t{}\n", w.id, clip(&w.owner), clip(&w.title)))
        .collect()
}

/// The text selected in the app in front of Bate's windows, or none (empty). Never the selection
/// of a password field.
pub fn selection(wins: &[Win]) -> String {
    let Some(front) = wins.iter().find(|w| !is_bate(&w.owner)) else {
        return String::new();
    };
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(front.pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 2.0) };
    let Some(focus) = attr(&app, "AXFocusedUIElement") else {
        return String::new();
    };
    if text(&focus, "AXSubrole").as_deref() == Some("AXSecureTextField") {
        return String::new();
    }
    text(&focus, "AXSelectedText")
        .unwrap_or_default()
        .chars()
        .take(proto::desktop::MAX_TEXT)
        .collect()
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

    fn win(id: u32, owner: &str, title: &str) -> Win {
        Win {
            id,
            pid: 1,
            owner: owner.into(),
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
    fn only_bates_own_windows_block_a_capture_and_its_status_item_does_not() {
        assert!(
            !blocks_capture("Bate", STATUS_LAYER, 24.0),
            "the status item"
        );
        assert!(
            !blocks_capture("Bate", STATUS_LAYER, 37.0),
            "on a notched display"
        );
        assert!(blocks_capture("Bate", 0, 24.0), "a window");
        assert!(blocks_capture("Bate", 0, 700.0));
        assert!(
            blocks_capture("Bate", STATUS_LAYER, 340.0),
            "the Quick Ask panel"
        );
        assert!(blocks_capture("bate", 3, 200.0), "a floating panel");
        assert!(!blocks_capture("Notes", 0, 700.0));
        assert!(!blocks_capture("Notes", STATUS_LAYER, 24.0));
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
    fn the_bot_names_an_app_in_any_case_and_gets_its_front_window_unless_it_names_one() {
        let wins = [
            win(5, "Safari", "A"),
            win(7, "TextEdit", "Untitled"),
            win(9, "TextEdit", "B"),
        ];
        assert_eq!(find(&wins, "textedit ", None).unwrap().id, 7);
        assert_eq!(find(&wins, "TextEdit", Some(9)).unwrap().id, 9);
        assert_eq!(
            find(&wins, "TextEdit", Some(5)).err().unwrap(),
            "TextEdit has no window 5; its windows: 7, 9."
        );
        assert_eq!(
            find(&wins, "Notes", None).err().unwrap(),
            "No app named Notes has a window on screen. Apps that have: Safari, TextEdit."
        );
    }

    #[test]
    fn windows_are_listed_under_their_app_without_line_breaks_in_titles() {
        let wins = [
            win(7, "TextEdit", "Un\ntitled"),
            win(5, "Safari", "A"),
            win(9, "TextEdit", "B"),
        ];
        assert_eq!(
            apps_text(&wins),
            "TextEdit\n  window 7 \"Un titled\" 500x400\n  window 9 \"B\" 500x400\nSafari\n  window 5 \"A\" 500x400\n"
        );
    }

    #[test]
    fn the_pickers_list_has_one_line_per_window_and_none_of_bates_own() {
        let wins = [
            win(3, "Bate", "Quick Ask"),
            win(7, "TextEdit", "Un\ttitled"),
            win(5, "bate", "Bate"),
            win(9, "Safari", ""),
        ];
        assert_eq!(windows_list(&wins), "7\tTextEdit\tUn titled\n9\tSafari\t\n");
        assert_eq!(selection(&[win(3, "Bate", "x")]), "");
    }

    #[test]
    fn find_deduplicates_interleaved_app_names_preserving_order() {
        let wins = [
            win(1, "Safari", "One"),
            win(2, "Notes", "Note"),
            win(3, "Safari", "Two"),
        ];
        assert_eq!(
            find(&wins, "Finder", None).err().unwrap(),
            "No app named Finder has a window on screen. Apps that have: Safari, Notes."
        );
    }

    #[test]
    fn key_codes_cover_named_keys_alphanumerics_punctuation_and_reject_unknown() {
        let named = [
            ("return", 0x24),
            ("enter", 0x24),
            ("tab", 0x30),
            ("space", 0x31),
            ("escape", 0x35),
            ("esc", 0x35),
            ("delete", 0x33),
            ("backspace", 0x33),
            ("forward_delete", 0x75),
            ("left", 0x7B),
            ("right", 0x7C),
            ("down", 0x7D),
            ("up", 0x7E),
            ("home", 0x73),
            ("end", 0x77),
            ("page_up", 0x74),
            ("page_down", 0x79),
            ("f1", 0x7A),
            ("f2", 0x78),
            ("f3", 0x63),
            ("f4", 0x76),
            ("f5", 0x60),
            ("f6", 0x61),
            ("f7", 0x62),
            ("f8", 0x64),
            ("f9", 0x65),
            ("f10", 0x6D),
            ("f11", 0x67),
            ("f12", 0x6F),
        ];
        for (name, code) in named {
            assert_eq!(key_code_for(name), Some(code), "key `{name}`");
        }
        for c in 'a'..='z' {
            let s = c.to_string();
            assert!(key_code_for(&s).is_some(), "letter `{s}`");
        }
        for c in '0'..='9' {
            let s = c.to_string();
            assert!(key_code_for(&s).is_some(), "digit `{s}`");
        }
        for p in ["-", "=", "[", "]", ";", "'", ",", ".", "/", "\\", "`"] {
            assert!(key_code_for(p).is_some(), "punctuation `{p}`");
        }
        for bad in ["", " ", "Return", "A", "f13", "cmd", "ab", "€"] {
            assert_eq!(key_code_for(bad), None, "unexpected code for `{bad}`");
        }
    }

    #[test]
    fn modifier_flags_combine_cgevent_bitmasks() {
        assert_eq!(modifier_flags(&[]), 0);
        assert_eq!(modifier_flags(&[Modifier::Shift]), 1 << 17);
        assert_eq!(modifier_flags(&[Modifier::Control]), 1 << 18);
        assert_eq!(modifier_flags(&[Modifier::Option]), 1 << 19);
        assert_eq!(modifier_flags(&[Modifier::Command]), 1 << 20);
        assert_eq!(
            modifier_flags(&[Modifier::Command, Modifier::Shift]),
            (1 << 20) | (1 << 17)
        );
        assert_eq!(
            modifier_flags(&[
                Modifier::Command,
                Modifier::Shift,
                Modifier::Option,
                Modifier::Control,
            ]),
            (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20)
        );
    }

    #[test]
    fn tree_element_zero_returns_error_instead_of_underflowing() {
        let tree = Tree {
            pid: 1,
            window: 1,
            elements: vec![CFString::new("btn").as_CFType()],
        };
        assert!(tree.element(0).is_err());
        assert!(tree.element(1).is_ok());
        assert!(tree.element(2).is_err());
    }

    #[test]
    fn window_id_array_stores_raw_window_ids() {
        let array = window_id_array(&[42, 1337]).unwrap();
        // SAFETY: `array` is a CFArray created by `window_id_array` with raw pointer-sized IDs.
        unsafe {
            assert_eq!(CFArrayGetCount(array.as_CFTypeRef().cast()), 2);
            assert_eq!(
                CFArrayGetValueAtIndex(array.as_CFTypeRef().cast(), 0).addr(),
                42
            );
            assert_eq!(
                CFArrayGetValueAtIndex(array.as_CFTypeRef().cast(), 1).addr(),
                1337
            );
        }
        let empty = window_id_array(&[]).unwrap();
        // SAFETY: `empty` is an empty CFArray.
        assert_eq!(unsafe { CFArrayGetCount(empty.as_CFTypeRef().cast()) }, 0);
    }

    #[test]
    fn screencapture_args_builds_window_and_fullscreen_invocations() {
        let path = Path::new("/tmp/bate-test-shot.png");
        assert_eq!(
            screencapture_args(Some(42), path),
            vec![
                OsString::from("-x"),
                OsString::from("-o"),
                OsString::from("-t"),
                OsString::from("png"),
                OsString::from("-l"),
                OsString::from("42"),
                OsString::from("/tmp/bate-test-shot.png"),
            ]
        );
        assert_eq!(
            screencapture_args(None, path),
            vec![
                OsString::from("-x"),
                OsString::from("-t"),
                OsString::from("png"),
                OsString::from("/tmp/bate-test-shot.png"),
            ]
        );
    }

    #[test]
    fn chunk_type_text_respects_boundaries_and_utf8() {
        assert!(chunk_type_text("").is_empty());
        assert_eq!(chunk_type_text("hello"), vec!["hello"]);

        let exact = "0123456789abcdef";
        assert_eq!(exact.chars().count(), TYPE_CHUNK_CHARS);
        assert_eq!(chunk_type_text(exact), vec![exact]);

        let over = "0123456789abcdefg";
        assert_eq!(chunk_type_text(over), vec!["0123456789abcdef", "g"]);

        let double_exact = format!("{exact}{exact}");
        assert_eq!(chunk_type_text(&double_exact), vec![exact, exact]);

        let emojis = "😀".repeat(20);
        let chunks = chunk_type_text(&emojis);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].chars().count(), 16);
        assert_eq!(chunks[1].chars().count(), 4);
        assert_eq!(chunks.concat(), emojis);

        let mixed = "héllo wörld 🚀 1234567890";
        let chunks = chunk_type_text(mixed);
        assert_eq!(chunks.concat(), mixed);
        assert!(chunks.iter().all(|c| c.chars().count() <= TYPE_CHUNK_CHARS));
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
    fn menu_label_matching_trims_and_ignores_case() {
        assert!(menu_label_matches("File", "file"));
        assert!(menu_label_matches(" Save As… ", "save as…"));
        assert!(!menu_label_matches("Save", "Save As"));
    }

    #[test]
    fn validate_png_bytes_enforces_header_and_bounds() {
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(&[0u8; 16]);
        assert!(validate_png_bytes(&png, 64).is_ok());
        assert!(validate_png_bytes(&png, png.len()).is_ok());

        assert!(validate_png_bytes(b"", 64).is_err());
        assert!(validate_png_bytes(b"not a png file", 64).is_err());
        assert!(validate_png_bytes(&PNG_MAGIC[..7], 64).is_err());
        assert!(validate_png_bytes(&png, png.len() - 1).is_err());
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
