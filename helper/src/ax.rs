//! What the helper does in other apps: lists their windows, reads a window's accessibility
//! tree, acts on its elements, posts keys to one app, takes a picture of one window, and
//! builds bounded active-window context snapshots. Every capture and control surface enforces
//! the sensitive-app and banking denylist fail-closed.

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetTypeID, CFArrayGetValueAtIndex};
use core_foundation_sys::base::{CFGetTypeID, CFRelease};
use core_foundation_sys::data::{
    CFDataCreateMutable, CFDataGetBytePtr, CFDataGetLength, CFMutableDataRef,
};
use core_foundation_sys::dictionary::CFDictionaryGetValue;
use proto::desktop::{
    ActiveContext, Denylist, MAX_CONTEXT_BYTES, MAX_TREE_BYTES, Permissions, SENSITIVE_APP_ERROR,
    pid_exe, truncate_utf8_bytes,
};
use std::collections::HashMap;
use std::ffi::{OsStr, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null;
use std::sync::Once;
use std::time::{Duration, Instant};

/// Most elements one `look` lists; the rest of a big window is cut.
const MAX_ELEMENTS: usize = 500;
const MAX_DEPTH: usize = 30;
/// A window of an app that does not answer is read for this long at most.
const READ_TIME: Duration = Duration::from_secs(10);
/// Longest label or value shown for one element.
const MAX_LABEL: usize = 200;

type Raw = *const c_void;

#[repr(C)]
struct CGPoint {
    x: f64,
    y: f64,
}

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
    fn AXUIElementCopyAttributeValue(element: Raw, attribute: Raw, value: *mut Raw) -> i32;
    fn AXUIElementSetAttributeValue(element: Raw, attribute: Raw, value: Raw) -> i32;
    fn AXUIElementPerformAction(element: Raw, action: Raw) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Raw, seconds: f32) -> i32;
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
    pub title: String,
    pub width: i64,
    pub height: i64,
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

fn bundle_id_for_pid(pid: i32, cache: &mut HashMap<i32, Option<String>>) -> Option<String> {
    if let Some(cached) = cache.get(&pid) {
        return cached.clone();
    }
    let resolved = pid_exe(pid).and_then(|exe| bundle_id_for_exe(&exe));
    cache.insert(pid, resolved.clone());
    resolved
}

/// Refuses fail-closed if `win` belongs to a protected app, bundle ID, or sensitive window title.
pub fn check_window_allowed(win: &Win, denylist: &Denylist) -> Result<(), String> {
    if denylist.is_sensitive_app(&win.owner, win.bundle_id.as_deref(), Some(&win.title)) {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    Ok(())
}

/// Refuses fail-closed if any visible non-Bate window on screen matches the denylist.
pub fn check_screen_allowed(wins: &[Win], denylist: &Denylist) -> Result<(), String> {
    for win in wins {
        if is_bate(&win.owner) {
            continue;
        }
        check_window_allowed(win, denylist)?;
    }
    Ok(())
}

/// Filters all denylisted windows out of `wins`.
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
pub fn raw_windows() -> Vec<Win> {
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
    let mut bundles = HashMap::new();
    for i in 0..count {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        // Layer 0 is where an app's own windows are: menus, the Dock and overlays are not.
        if int(get(entry, "kCGWindowLayer")) != Some(0) {
            continue;
        }
        let Some(bounds) = get(entry, "kCGWindowBounds") else {
            continue;
        };
        let size = |key| {
            float(get(bounds.as_CFTypeRef(), key))
                .unwrap_or(0.0)
                .round() as i64
        };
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
        wins.push(Win {
            id: id as u32,
            pid,
            owner,
            bundle_id: bundle_id_for_pid(pid, &mut bundles),
            // Without Screen Recording macOS leaves the title out.
            title: string(get(entry, "kCGWindowName")).unwrap_or_default(),
            width,
            height,
        });
    }
    wins
}

/// The non-sensitive windows on screen, front to back. Denylisted windows are always filtered out.
pub fn windows(denylist: &Denylist) -> Vec<Win> {
    filter_windows(raw_windows(), denylist)
}

/// The apps and their windows, as the bot reads them. Denylisted windows are always omitted.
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
/// requested app or matched window is on the denylist.
pub fn find_target<'a>(
    raw_wins: &'a [Win],
    app: &str,
    window: Option<u32>,
    denylist: &Denylist,
) -> Result<&'a Win, String> {
    let app = app.trim();
    if denylist.is_sensitive_app(app, None, None) {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    let of_app: Vec<&Win> = raw_wins
        .iter()
        .filter(|w| w.owner.to_lowercase() == app.to_lowercase())
        .collect();
    let Some(front) = of_app.first() else {
        let mut owners: Vec<&str> = raw_wins
            .iter()
            .filter(|w| check_window_allowed(w, denylist).is_ok())
            .map(|w| w.owner.as_str())
            .collect();
        owners.dedup();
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
    pub owner: String,
    pub bundle_id: Option<String>,
    pub title: String,
    elements: Vec<CFType>,
}

impl Tree {
    fn element(&self, number: u32) -> Result<&CFType, String> {
        self.elements
            .get(number as usize - 1)
            .ok_or_else(|| format!("There is no element {number} in the window: look again."))
    }

    fn check_allowed(&self, denylist: &Denylist) -> Result<(), String> {
        if denylist.is_sensitive_app(&self.owner, self.bundle_id.as_deref(), Some(&self.title)) {
            return Err(SENSITIVE_APP_ERROR.into());
        }
        Ok(())
    }
}

fn window_element(win: &Win) -> Result<CFType, String> {
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(win.pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 5.0) };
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

fn walk(
    element: &CFType,
    depth: usize,
    tree: &mut Tree,
    out: &mut String,
    until: Instant,
    max_bytes: usize,
) {
    if tree.elements.len() >= MAX_ELEMENTS
        || depth > MAX_DEPTH
        || out.len() >= max_bytes
        || Instant::now() > until
    {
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
    if out.len() >= max_bytes {
        return;
    }
    for child in children(element, "AXChildren") {
        walk(&child, depth + 1, tree, out, until, max_bytes);
        if out.len() >= max_bytes {
            break;
        }
    }
}

/// Applies the hard UTF-8 safe byte cap to a rendered AX tree string.
pub fn bound_tree_output(raw: &str, max_bytes: usize) -> (String, bool) {
    truncate_utf8_bytes(raw, max_bytes)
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
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(root.as_CFTypeRef(), 5.0) };
    // Without Screen Recording, CGWindowName can be empty; re-check the live AX title fail-closed.
    let live_title = text(&root, "AXTitle").unwrap_or_default();
    let effective_title = if win.title.is_empty() {
        live_title.as_str()
    } else {
        win.title.as_str()
    };
    if !live_title.is_empty()
        && denylist.is_sensitive_app(&win.owner, win.bundle_id.as_deref(), Some(&live_title))
    {
        return Err(SENSITIVE_APP_ERROR.into());
    }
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
    walk(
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
    let (bounded, byte_truncated) = bound_tree_output(&out, max_bytes);
    Ok((bounded, tree, byte_truncated || element_capped))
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
    let front = raw_wins.iter().find(|w| !is_bate(&w.owner));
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
    tree.check_allowed(denylist)?;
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

pub fn set_value(
    tree: &Tree,
    number: u32,
    value: &str,
    denylist: &Denylist,
) -> Result<String, String> {
    tree.check_allowed(denylist)?;
    let element = tree.element(number)?;
    set(element, "AXValue", &CFString::new(value).as_CFType())?;
    Ok(format!("Set element {number}."))
}

/// Types `text` into the element (focused first) or into what has the focus, by posting key
/// events to the app's process: the user's front app and pointer stay where they are.
/// shortcut: one event pair per character with no pause, which an app that is slow to take
/// input may drop from; add a pause when one does.
pub fn type_text(
    win: &Win,
    tree: Option<(&Tree, u32)>,
    text: &str,
    denylist: &Denylist,
) -> Result<String, String> {
    check_window_allowed(win, denylist)?;
    if let Some((tree, number)) = tree {
        tree.check_allowed(denylist)?;
        set(
            tree.element(number)?,
            "AXFocused",
            &CFBoolean::true_value().as_CFType(),
        )?;
    }
    for c in text.chars() {
        let mut units = [0u16; 2];
        match c {
            '\n' => key(win.pid, 36, &[]),
            '\t' => key(win.pid, 48, &[]),
            c => key(win.pid, 0, c.encode_utf16(&mut units)),
        }
    }
    Ok(format!("Typed {} characters.", text.chars().count()))
}

/// A key press and release for the app `pid`; `units` is the text the key types, if any.
fn key(pid: i32, code: u16, units: &[u16]) {
    for down in [true, false] {
        // SAFETY: a null source is the combined state; the event is ours and released below.
        unsafe {
            let event = CGEventCreateKeyboardEvent(null(), code, down);
            if event.is_null() {
                return;
            }
            // No modifier the user holds goes with the key.
            CGEventSetFlags(event, 0);
            if !units.is_empty() {
                CGEventKeyboardSetUnicodeString(event, units.len(), units.as_ptr());
            }
            CGEventPostToPid(pid, event);
            CFRelease(event);
        }
    }
}

/// A PNG of the window, even where other windows cover it. Refuses fail-closed if denylisted.
pub fn screenshot(win: &Win, denylist: &Denylist) -> Result<Vec<u8>, String> {
    check_window_allowed(win, denylist)?;
    // Only this window (8), without its shadow (1).
    // SAFETY: plain call; the image is ours and `encode` releases it.
    let image = unsafe { CGWindowListCreateImage(null_rect(), 8, win.id, 1) };
    if image.is_null() {
        return Err(format!("Could not take a picture of window {}.", win.id));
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

/// A PNG of the main display, drawn from every window on screen but Bate's own: Quick Ask's
/// panel, which is up while it asks, is not in the picture. Refuses fail-closed if ANY visible
/// on-screen window matches the denylist.
pub fn screen(denylist: &Denylist) -> Result<Vec<u8>, String> {
    // On screen only (1): the desktop, menu bar, and auth sheets are listed too.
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
    let mut visible = Vec::new();
    let mut bundles = HashMap::new();
    for i in 0..count {
        // SAFETY: `i` is in range; the entries are dictionaries.
        let entry = unsafe { CFArrayGetValueAtIndex(list.as_CFTypeRef().cast(), i) };
        let owner = string(get(entry, "kCGWindowOwnerName")).unwrap_or_default();
        if is_bate(&owner) {
            continue;
        }
        let alpha = float(get(entry, "kCGWindowAlpha")).unwrap_or(1.0);
        let (width, height) = get(entry, "kCGWindowBounds")
            .map(|bounds| {
                let size = |key| {
                    float(get(bounds.as_CFTypeRef(), key))
                        .unwrap_or(0.0)
                        .round() as i64
                };
                (size("Width"), size("Height"))
            })
            .unwrap_or((0, 0));
        if alpha > 0.0 && width >= 2 && height >= 2 && !owner.is_empty() {
            let pid = int(get(entry, "kCGWindowOwnerPID")).unwrap_or(0) as i32;
            let id = int(get(entry, "kCGWindowNumber")).unwrap_or(0) as u32;
            visible.push(Win {
                id,
                pid,
                owner,
                bundle_id: bundle_id_for_pid(pid, &mut bundles),
                title: string(get(entry, "kCGWindowName")).unwrap_or_default(),
                width,
                height,
            });
        }
        if let Some(id) = int(get(entry, "kCGWindowNumber")) {
            ids.push(CFNumber::from(id as i32));
        }
    }
    // Fail closed if any visible on-screen window is sensitive (password manager, banking, auth).
    check_screen_allowed(&visible, denylist)?;
    let ids = CFArray::from_CFTypes(&ids);
    // SAFETY: plain calls; the array outlives the call, the image is ours and `encode` releases it.
    let image = unsafe {
        CGWindowListCreateImageFromArray(
            CGDisplayBounds(CGMainDisplayID()),
            ids.as_concrete_TypeRef().cast(),
            0,
        )
    };
    if image.is_null() {
        return Err("Could not take a picture of the screen.".into());
    }
    encode(image)
}

/// Bate's own windows: the app, its Quick Ask panel.
fn is_bate(owner: &str) -> bool {
    owner.eq_ignore_ascii_case("bate")
}

/// The windows on screen that are not Bate's or denylisted, one to a line: `id`, app and title,
/// with tabs between.
pub fn windows_list(wins: &[Win], denylist: &Denylist) -> String {
    wins.iter()
        .filter(|w| !is_bate(&w.owner) && check_window_allowed(w, denylist).is_ok())
        .map(|w| format!("{}\t{}\t{}\n", w.id, clip(&w.owner), clip(&w.title)))
        .collect()
}

/// The text selected in the app in front of Bate's windows, or none (empty). Refuses fail-closed
/// if the frontmost non-Bate app or window is denylisted. Never reads a password field.
pub fn selection(raw_wins: &[Win], denylist: &Denylist) -> Result<String, String> {
    let Some(front) = raw_wins.iter().find(|w| !is_bate(&w.owner)) else {
        return Ok(String::new());
    };
    check_window_allowed(front, denylist)?;
    // SAFETY: plain call; the application element is ours (create rule).
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(front.pid)) };
    // An app that hangs must not hang the helper with it.
    // SAFETY: valid element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 2.0) };
    if let Some(focused_win) = attr(&app, "AXFocusedWindow")
        && let Some(live_title) = text(&focused_win, "AXTitle")
        && denylist.is_sensitive_app(&front.owner, front.bundle_id.as_deref(), Some(&live_title))
    {
        return Err(SENSITIVE_APP_ERROR.into());
    }
    let Some(focus) = attr(&app, "AXFocusedUIElement") else {
        return Ok(String::new());
    };
    if text(&focus, "AXSubrole").as_deref() == Some("AXSecureTextField") {
        return Ok(String::new());
    }
    Ok(text(&focus, "AXSelectedText")
        .unwrap_or_default()
        .chars()
        .take(proto::desktop::MAX_TEXT)
        .collect())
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
            bundle_id: None,
            title: title.into(),
            width: 500,
            height: 400,
        }
    }

    fn win_with_bundle(id: u32, owner: &str, bundle: &str, title: &str) -> Win {
        Win {
            id,
            pid: 1,
            owner: owner.into(),
            bundle_id: Some(bundle.into()),
            title: title.into(),
            width: 500,
            height: 400,
        }
    }

    #[test]
    fn the_bot_names_an_app_in_any_case_and_gets_its_front_window_unless_it_names_one() {
        let dl = Denylist::new();
        let wins = [
            win(5, "Safari", "A"),
            win(7, "TextEdit", "Untitled"),
            win(9, "TextEdit", "B"),
        ];
        assert_eq!(find_target(&wins, "textedit ", None, &dl).unwrap().id, 7);
        assert_eq!(find_target(&wins, "TextEdit", Some(9), &dl).unwrap().id, 9);
        assert_eq!(
            find_target(&wins, "TextEdit", Some(5), &dl).err().unwrap(),
            "TextEdit has no window 5; its windows: 7, 9."
        );
        assert_eq!(
            find_target(&wins, "Notes", None, &dl).err().unwrap(),
            "No app named Notes has a window on screen. Apps that have: Safari, TextEdit."
        );
    }

    #[test]
    fn windows_are_listed_under_their_app_without_line_breaks_in_titles() {
        let dl = Denylist::new();
        let wins = [
            win(7, "TextEdit", "Un\ntitled"),
            win(5, "Safari", "A"),
            win(9, "TextEdit", "B"),
        ];
        assert_eq!(
            apps_text(&wins, &dl),
            "TextEdit\n  window 7 \"Un titled\" 500x400\n  window 9 \"B\" 500x400\nSafari\n  window 5 \"A\" 500x400\n"
        );
    }

    #[test]
    fn the_pickers_list_has_one_line_per_window_and_none_of_bates_own() {
        let dl = Denylist::new();
        let wins = [
            win(3, "Bate", "Quick Ask"),
            win(7, "TextEdit", "Un\ttitled"),
            win(5, "bate", "Bate"),
            win(9, "Safari", ""),
        ];
        assert_eq!(
            windows_list(&wins, &dl),
            "7\tTextEdit\tUn titled\n9\tSafari\t\n"
        );
        assert_eq!(selection(&[win(3, "Bate", "x")], &dl), Ok(String::new()));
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
        assert_eq!(selection(&mixed, &dl).unwrap_err(), SENSITIVE_APP_ERROR);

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
        let (bounded, truncated) = bound_tree_output(&giant, MAX_TREE_BYTES);
        assert!(truncated);
        assert!(bounded.len() <= MAX_TREE_BYTES);
        assert!(bounded.contains("[truncated]"));
        assert!(std::str::from_utf8(bounded.as_bytes()).is_ok());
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
    fn bundle_id_is_read_from_enclosing_app_bundle_plist() {
        let dir = std::env::temp_dir().join(format!("helper-bundle-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let macos = dir.join("Demo.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(
            dir.join("Demo.app/Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.example.demo</string></dict></plist>"#,
        )
        .unwrap();
        let exe = macos.join("Demo");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(bundle_id_for_exe(&exe).as_deref(), Some("com.example.demo"));
        assert_eq!(bundle_id_for_exe(Path::new("/usr/bin/true")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
