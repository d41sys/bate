//! The helper app's protocol: what the service asks of `Bate Helper` and what it answers, as
//! frames over the helper's socket. The rules are in `PROTOCOL.md`.

use crate::keys;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ffi::OsStr;
#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "macos")]
use std::os::unix::net::UnixStream;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

/// Largest frame either way, newline included. A screenshot comes as base64.
pub const MAX_FRAME: usize = 64 << 20;
/// Most characters of one `type` or `set_value`.
pub const MAX_TEXT: usize = 10_000;
/// Hard byte cap on a window's accessibility tree output.
pub const MAX_TREE_BYTES: usize = 32_768;
/// Hard byte cap on a serialized active-window context snapshot.
pub const MAX_CONTEXT_BYTES: usize = 16_384;
/// Marker appended when text is cut to fit a byte cap.
pub const TRUNCATED_MARKER: &str = "\n[truncated]";
/// Error returned fail-closed whenever a sensitive application or window is targeted or exposed.
pub const SENSITIVE_APP_ERROR: &str =
    "Refused: sensitive application is protected from screen access";
/// Local-only extra denylist file inside `$APPD_HOME` (never synced externally).
pub const DENYLIST_FILE: &str = "desktop-denylist.txt";
/// Local-only environment variable adding extra denylist entries (comma or newline separated).
pub const DENYLIST_ENV: &str = "BATE_DESKTOP_DENYLIST";
/// Most bytes read from the local extra denylist file.
const MAX_DENYLIST_FILE_BYTES: u64 = 64 << 10;
/// Most characters of an app's name.
const MAX_APP: usize = 200;
/// Most messages one `messages` call returns, and how many it returns without a `limit`.
pub const MAX_MESSAGES: u32 = 50;
pub const DEFAULT_MESSAGES: u32 = 20;
/// Most characters of a search or of a person's address.
const MAX_QUERY: usize = 200;
/// Most segments in a `menu` path (e.g. `["File", "Export As", "PDF"]`).
pub const MAX_MENU_DEPTH: usize = 5;
/// Most characters in one `menu` segment label.
pub const MAX_MENU_LABEL: usize = 120;
/// Largest pixel delta in either axis of a `scroll` call.
pub const MAX_SCROLL_DELTA: i32 = 2000;
/// Largest window-relative coordinate of a `click` call.
pub const MAX_CLICK_COORD: f64 = 16_384.0;
/// Most modifiers in one `key_chord`.
const MAX_MODIFIERS: usize = 4;

/// Modifier keys held during a `key_chord`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Modifier {
    #[serde(alias = "cmd", alias = "meta")]
    Command,
    Shift,
    #[serde(alias = "alt", alias = "opt")]
    Option,
    #[serde(alias = "ctrl")]
    Control,
}

impl Modifier {
    /// Short human-readable label used in permission prompts and chord formatting.
    pub fn as_str(self) -> &'static str {
        match self {
            Modifier::Command => "cmd",
            Modifier::Shift => "shift",
            Modifier::Option => "option",
            Modifier::Control => "ctrl",
        }
    }
}

/// macOS privacy permissions reported alongside active-window context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

/// Bounded snapshot of the active frontmost window and macOS permission state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub ax_summary: String,
    pub truncated: bool,
    pub permissions: Permissions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_missing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
}

impl ActiveContext {
    /// Permission-missing reason and user guidance for a given macOS permission state.
    pub fn permission_notice(permissions: Permissions) -> (Option<String>, Option<String>) {
        match (permissions.accessibility, permissions.screen_recording) {
            (true, true) => (None, None),
            (false, false) => (
                Some("accessibility, screen_recording".into()),
                Some(
                    "Allow Bate Helper in System Settings > Privacy & Security > Accessibility and Screen Recording."
                        .into(),
                ),
            ),
            (false, true) => (
                Some("accessibility".into()),
                Some(
                    "Allow Bate Helper in System Settings > Privacy & Security > Accessibility."
                        .into(),
                ),
            ),
            (true, false) => (
                Some("screen_recording".into()),
                Some(
                    "Window titles and screenshots require Screen Recording in System Settings > Privacy & Security > Screen Recording."
                        .into(),
                ),
            ),
        }
    }

    /// Structured graceful fallback when macOS Accessibility permission is not granted.
    pub fn permission_fallback(
        app: Option<String>,
        bundle_id: Option<String>,
        title: Option<String>,
        permissions: Permissions,
    ) -> ActiveContext {
        let (permission_missing, guidance) = Self::permission_notice(permissions);
        ActiveContext {
            app,
            bundle_id,
            title,
            ax_summary: String::new(),
            truncated: false,
            permissions,
            permission_missing,
            guidance,
        }
        .into_bounded(MAX_CONTEXT_BYTES)
    }

    /// Enforces a hard byte cap on the serialized JSON representation of this snapshot.
    pub fn into_bounded(mut self, max_bytes: usize) -> ActiveContext {
        let clip_opt = |field: &mut Option<String>, limit: usize, truncated: &mut bool| {
            if let Some(s) = field.as_mut()
                && s.len() > limit
            {
                let (cut, _) = truncate_utf8_bytes(s, limit);
                *s = cut;
                *truncated = true;
            }
        };
        clip_opt(&mut self.app, 200, &mut self.truncated);
        clip_opt(&mut self.bundle_id, 200, &mut self.truncated);
        clip_opt(&mut self.title, 512, &mut self.truncated);

        if let Ok(json) = serde_json::to_string(&self)
            && json.len() <= max_bytes
        {
            return self;
        }

        let original = std::mem::take(&mut self.ax_summary);
        self.truncated = true;
        let empty_len = serde_json::to_string(&self).map_or(max_bytes, |s| s.len());
        if empty_len >= max_bytes {
            return self;
        }
        let mut budget = (max_bytes - empty_len).min(original.len());
        loop {
            let (candidate, _) = truncate_utf8_bytes(&original, budget);
            self.ax_summary = candidate;
            match serde_json::to_string(&self) {
                Ok(json) if json.len() <= max_bytes => return self,
                Ok(json) if budget > 0 => {
                    let over = json.len() - max_bytes;
                    budget = budget.saturating_sub(over.max(1));
                }
                _ => {
                    self.ax_summary.clear();
                    return self;
                }
            }
        }
    }

    /// Serializes this snapshot to JSON strictly bounded to `MAX_CONTEXT_BYTES`.
    pub fn to_bounded_json(&self) -> String {
        let bounded = self.clone().into_bounded(MAX_CONTEXT_BYTES);
        serde_json::to_string(&bounded).unwrap_or_else(|_| "{}".into())
    }
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes, appending `[truncated]` when cut.
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    if max_bytes == 0 {
        return (String::new(), true);
    }
    if max_bytes >= TRUNCATED_MARKER.len() {
        let keep = text.floor_char_boundary(max_bytes - TRUNCATED_MARKER.len());
        let mut out = String::with_capacity(keep + TRUNCATED_MARKER.len());
        out.push_str(&text[..keep]);
        out.push_str(TRUNCATED_MARKER);
        return (out, true);
    }
    let marker = TRUNCATED_MARKER.trim_start_matches('\n');
    let keep = marker.floor_char_boundary(max_bytes);
    (marker[..keep].to_owned(), true)
}

/// Built-in always-blocked app names (password managers, credential vaults, macOS auth/TCC UI).
const BUILTIN_DENY_APPS: &[&str] = &[
    "1password",
    "keychain access",
    "passwords",
    "bitwarden",
    "keepassxc",
    "dashlane",
    "lastpass",
    "enpass",
    "nordpass",
    "proton pass",
    "securityagent",
    "coreservicesuiagent",
    "localauthenticationuiagent",
    "usernotificationcenter",
];

/// Built-in always-blocked bundle identifier prefixes (matched exact or before `.` / `-`).
const BUILTIN_DENY_BUNDLES: &[&str] = &[
    "com.1password",
    "com.agilebits",
    "com.apple.keychainaccess",
    "com.apple.passwords",
    "com.bitwarden",
    "org.keepassxc",
    "com.dashlane",
    "com.lastpass",
    "in.sinew.enpass",
    "com.nordpass",
    "me.proton.pass",
    "ch.protonmail.pass",
    "com.proton.pass",
    "com.apple.securityagent",
    "com.apple.coreservices.uiagent",
    "com.apple.localauthenticationuiagent",
    "com.apple.usernotificationcenter",
];

/// Built-in always-blocked window title phrases (vaults, banking, brokerage, payment cards).
const BUILTIN_DENY_TITLES: &[&str] = &[
    // Password manager / vault web or app titles
    "1password",
    "keychain access",
    "bitwarden",
    "keepassxc",
    "dashlane",
    "lastpass",
    "enpass",
    "nordpass",
    "proton pass",
    // Banking, wire transfers, card statements & payment details
    "online banking",
    "mobile banking",
    "internet banking",
    "private banking",
    "business banking",
    "wire transfer",
    "bank transfer",
    "ach transfer",
    "funds transfer",
    "money transfer",
    "credit card statement",
    "credit card",
    "debit card",
    "card statement",
    "bank statement",
    "account statement",
    "billing statement",
    "payment details",
    "payment method",
    "card number",
    // Major banks, brokerages & payment dashboards/checkouts
    "bank of america",
    "bankofamerica",
    "wells fargo",
    "wellsfargo",
    "citibank",
    "citicards",
    "capital one",
    "capitalone",
    "charles schwab",
    "schwab",
    "vanguard",
    "stripe dashboard",
    "stripe checkout",
    "dashboard.stripe.com",
    "checkout.stripe.com",
    "paypal checkout",
    "paypal.com",
    "chase.com",
    "jpmorgan",
    "jp morgan",
    "american express",
    "amex",
    "goldman sachs",
    "morgan stanley",
    "td bank",
    "pnc bank",
    "u.s. bank",
    "us bank",
    "hsbc",
    "barclays",
    "ally bank",
    "discover card",
    "mercury bank",
    "robinhood",
    "coinbase",
    "etrade",
    "e*trade",
    "interactive brokers",
];

/// Code/document file extensions that indicate a source file rather than a live banking website.
const CODE_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "c", "cc", "cpp", "h", "hpp", "java",
    "kt", "swift", "rb", "php", "cs", "md", "txt", "json", "toml", "yaml", "yml", "xml", "html",
    "css", "scss", "sql", "sh", "bash", "zsh", "lock", "log", "csv",
];

const CHASE_FINANCE_CONTEXT: &[&str] = &[
    "sign in",
    "signin",
    "log in",
    "login",
    "bank",
    "banking",
    "online",
    "account",
    "card",
    "statement",
    "transfer",
    "payment",
    "checking",
    "savings",
    "sapphire",
    "credit",
];

const PAYPAL_FINANCE_CONTEXT: &[&str] = &[
    "checkout",
    "sign in",
    "signin",
    "log in",
    "login",
    "wallet",
    "send money",
    "transfer",
    "account",
    "billing",
    "balance",
    "activity",
];

const CHECKOUT_PAYMENT_CONTEXT: &[&str] = &[
    "payment",
    "billing",
    "credit card",
    "debit card",
    "card number",
    "cvv",
    "paypal",
    "stripe",
    "apple pay",
    "shop pay",
    "order payment",
];

const NON_FINANCIAL_FIDELITY_CONTEXT: &[&str] = &[
    "high fidelity",
    "low fidelity",
    "audio fidelity",
    "color fidelity",
    "visual fidelity",
    "signal fidelity",
];

const FINANCIAL_FIDELITY_CONTEXT: &[&str] = &[
    "investments",
    "brokerage",
    "portfolio",
    "401k",
    "401(k)",
    "ira",
    "netbenefits",
    "fidelity.com",
    "account",
    "sign in",
    "log in",
    "banking",
];

/// Deterministic, fail-closed denylist protecting password managers, auth prompts, and banking
/// windows. Built-in entries can never be removed or bypassed; optional local-only extra entries
/// may only strengthen the denylist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Denylist {
    extra_apps: Vec<String>,
    extra_bundle_ids: Vec<String>,
    extra_titles: Vec<String>,
}

impl Denylist {
    /// Creates a denylist with only the mandatory built-in protections.
    pub fn new() -> Denylist {
        Denylist::default()
    }

    /// Creates a denylist with built-in protections plus optional local-only extra entries.
    ///
    /// Entry syntax (case-insensitive):
    /// - `title:<pattern>` blocks matching window titles
    /// - `bundle:<id>` or reverse-DNS string (e.g. `com.example.vault`, `com.example.*`) blocks bundle IDs
    /// - `app:<name>` or bare name blocks matching app names
    pub fn with_extras<I, S>(entries: I) -> Denylist
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut list = Denylist::new();
        for raw in entries {
            list.add_entry(raw.as_ref());
        }
        list
    }

    /// Loads optional local-only extra entries from `<home>/desktop-denylist.txt` and
    /// `$BATE_DESKTOP_DENYLIST`. Missing or unreadable files are ignored; built-ins always apply.
    pub fn load_local(home: &Path) -> Denylist {
        let mut list = Denylist::new();
        let file = home.join(DENYLIST_FILE);
        if let Ok(meta) = std::fs::metadata(&file)
            && meta.is_file()
            && meta.len() <= MAX_DENYLIST_FILE_BYTES
            && let Ok(content) = std::fs::read_to_string(&file)
        {
            for line in content.lines() {
                list.add_entry(line);
            }
        }
        if let Ok(env) = std::env::var(DENYLIST_ENV) {
            for part in env.split([',', '\n']) {
                list.add_entry(part);
            }
        }
        list
    }

    fn add_entry(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return;
        }
        let lower = trimmed.to_lowercase();
        if let Some(pat) = lower.strip_prefix("title:") {
            let pat = pat.trim();
            if !pat.is_empty() {
                self.extra_titles.push(pat.to_owned());
            }
        } else if let Some(bundle) = lower.strip_prefix("bundle:") {
            let bundle = normalize_bundle_pattern(bundle);
            if !bundle.is_empty() {
                self.extra_bundle_ids.push(bundle);
            }
        } else if let Some(app) = lower.strip_prefix("app:") {
            let app = app.trim();
            if !app.is_empty() {
                self.extra_apps.push(app.to_owned());
            }
        } else if lower.contains('.') && !lower.contains(char::is_whitespace) {
            let bundle = normalize_bundle_pattern(&lower);
            if !bundle.is_empty() {
                self.extra_bundle_ids.push(bundle);
            }
        } else {
            self.extra_apps.push(lower);
        }
    }

    /// Returns `true` if the application, bundle identifier, or window title is protected.
    pub fn is_sensitive_app(
        &self,
        app_name: &str,
        bundle_id: Option<&str>,
        window_title: Option<&str>,
    ) -> bool {
        let app = app_name.trim().to_lowercase();
        if !app.is_empty() {
            if BUILTIN_DENY_APPS
                .iter()
                .any(|pat| app == *pat || contains_word_phrase(&app, pat, false))
            {
                return true;
            }
            if BUILTIN_DENY_BUNDLES
                .iter()
                .any(|pat| matches_bundle(&app, pat))
            {
                return true;
            }
            if self
                .extra_apps
                .iter()
                .any(|pat| app == *pat || contains_word_phrase(&app, pat, false))
            {
                return true;
            }
            if self
                .extra_bundle_ids
                .iter()
                .any(|pat| matches_bundle(&app, pat))
            {
                return true;
            }
        }

        if let Some(bundle) = bundle_id
            .map(|b| b.trim().to_lowercase())
            .filter(|b| !b.is_empty())
        {
            if BUILTIN_DENY_BUNDLES
                .iter()
                .any(|pat| matches_bundle(&bundle, pat))
            {
                return true;
            }
            if self
                .extra_bundle_ids
                .iter()
                .any(|pat| matches_bundle(&bundle, pat))
            {
                return true;
            }
        }

        if let Some(title) = window_title
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
        {
            if is_sensitive_title(&title) {
                return true;
            }
            if self
                .extra_titles
                .iter()
                .any(|pat| contains_word_phrase(&title, pat, false))
            {
                return true;
            }
        }

        false
    }
}

/// Checks the mandatory built-in sensitive-app and banking denylist.
pub fn is_sensitive_app(
    app_name: &str,
    bundle_id: Option<&str>,
    window_title: Option<&str>,
) -> bool {
    Denylist::new().is_sensitive_app(app_name, bundle_id, window_title)
}

fn normalize_bundle_pattern(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(".*")
        .trim_end_matches('*')
        .trim_end_matches('.')
        .to_owned()
}

fn matches_bundle(bundle: &str, prefix: &str) -> bool {
    if bundle == prefix {
        return true;
    }
    bundle
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('-'))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn has_code_extension(after: &str) -> bool {
    let Some(rest) = after.strip_prefix('.') else {
        return false;
    };
    let ext: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if ext.is_empty() {
        return false;
    }
    let after_ext = &rest[ext.len()..];
    if after_ext.chars().next().is_some_and(is_word_char) {
        return false;
    }
    CODE_EXTENSIONS.contains(&ext.as_str())
}

/// Word-boundary phrase match where `_` counts as part of a word (so `bank_test.rs` never matches
/// `bank`). When `ignore_code_files` is true, matches immediately followed by a source-file
/// extension (e.g. `fidelity.py`, `schwab.md`) are ignored.
fn contains_word_phrase(haystack: &str, needle: &str, ignore_code_files: bool) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let left_ok = haystack[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !is_word_char(c));
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !is_word_char(c));
        if left_ok && right_ok && (!ignore_code_files || !has_code_extension(&haystack[end..])) {
            return true;
        }
        let next = haystack[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + next;
    }
    false
}

fn is_sensitive_title(title: &str) -> bool {
    if BUILTIN_DENY_TITLES
        .iter()
        .any(|pat| contains_word_phrase(title, pat, true))
    {
        return true;
    }
    if contains_word_phrase(title, "fidelity", true) {
        let benign = NON_FINANCIAL_FIDELITY_CONTEXT
            .iter()
            .any(|pat| contains_word_phrase(title, pat, false));
        let financial = FINANCIAL_FIDELITY_CONTEXT
            .iter()
            .any(|pat| contains_word_phrase(title, pat, false));
        if !benign || financial {
            return true;
        }
    }
    if contains_word_phrase(title, "chase", true)
        && CHASE_FINANCE_CONTEXT
            .iter()
            .any(|ctx| contains_word_phrase(title, ctx, false))
    {
        return true;
    }
    if contains_word_phrase(title, "paypal", true)
        && PAYPAL_FINANCE_CONTEXT
            .iter()
            .any(|ctx| contains_word_phrase(title, ctx, false))
    {
        return true;
    }
    if contains_word_phrase(title, "checkout", true)
        && CHECKOUT_PAYMENT_CONTEXT
            .iter()
            .any(|ctx| contains_word_phrase(title, ctx, false))
    {
        return true;
    }
    false
}

/// What the bot may do to other apps. Closed: nothing else reaches the helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Call {
    /// The apps with a window on screen, and their windows.
    Apps,
    /// Bounded snapshot of the active frontmost window and macOS permission state.
    #[serde(rename = "context", alias = "active_context")]
    ActiveContext,
    /// The window's accessibility tree, its elements numbered.
    Look {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
    },
    /// A picture of the window, even where other windows cover it.
    Screenshot {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
    },
    /// Presses the element numbered by the last `look` of this window.
    Press {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        element: u32,
    },
    SetValue {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        element: u32,
        value: String,
    },
    /// Types into the element (which is focused first), or into what has the focus.
    Type {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element: Option<u32>,
    },
    /// Sends a validated keyboard shortcut (with optional modifiers) to the app/window.
    KeyChord {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        key: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<Modifier>,
    },
    /// Invokes a menu bar item by bounded path (1 to 5 labels, e.g. `["File", "Save"]`).
    Menu { app: String, path: Vec<String> },
    /// Scrolls by bounded pixel deltas (`-2000..=2000`) on a window or element.
    Scroll {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element: Option<u32>,
        dx: i32,
        dy: i32,
    },
    /// Clicks (or double-clicks) at bounded window-relative coordinates `(x, y)`.
    Click {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        double: bool,
    },
    /// The newest messages of the user's Messages history, or those with `query` in them;
    /// of the conversation with `with` only, if given. Needs Full Disk Access. Not a `desktop`
    /// action: it comes from the `messages` tool (`Call::history`), asked about as `apple_read`.
    Messages {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        limit: u32,
    },
    /// The text selected in the app in front. Not a `desktop` action: Quick Ask's own, which
    /// the service asks for when the person has switched it on. Needs Accessibility.
    Selection,
    /// The windows on screen, one line each: id, app and title, separated by tabs, for Quick Ask's
    /// picker. Not a
    /// `desktop` action.
    Windows,
    /// A picture of the whole screen without Bate's own windows, or of the window `window`.
    /// Not a `desktop` action. Needs Screen Recording.
    Screen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u32>,
    },
}

impl Call {
    /// Checks what the engine sent as a `desktop` action; the helper never sees anything else.
    pub fn parse(args: &Map<String, Value>) -> Result<Call, String> {
        let mut call: Call = serde_json::from_value(Value::Object(args.clone()))
            .map_err(|e| format!("not a desktop action: {e}"))?;
        match &mut call {
            // The `desktop` tool is asked about as `desktop`; reading messages is `apple_read`.
            Call::Messages { .. } | Call::Selection | Call::Windows | Call::Screen { .. } => {
                return Err("not a desktop action: it is not one a bot may ask for".into());
            }
            Call::Apps | Call::ActiveContext => {}
            Call::Look { app, .. } | Call::Screenshot { app, .. } => name(app)?,
            Call::Press { app, element, .. } => {
                name(app)?;
                number(*element)?;
            }
            Call::SetValue {
                app,
                element,
                value,
                ..
            } => {
                name(app)?;
                number(*element)?;
                text(value)?;
            }
            Call::Type {
                app,
                text: typed,
                element,
                ..
            } => {
                name(app)?;
                element.map_or(Ok(()), number)?;
                text(typed)?;
            }
            Call::KeyChord {
                app,
                key,
                modifiers,
                ..
            } => {
                name(app)?;
                *key = keys::key_name(key)?;
                modifiers_valid(modifiers)?;
                keys::system_chord(
                    key,
                    modifiers.contains(&Modifier::Command),
                    modifiers.contains(&Modifier::Shift),
                )?;
            }
            Call::Menu { app, path } => {
                name(app)?;
                menu_path(path)?;
            }
            Call::Scroll {
                app,
                element,
                dx,
                dy,
                ..
            } => {
                name(app)?;
                element.map_or(Ok(()), number)?;
                scroll_delta(*dx, *dy)?;
            }
            Call::Click { app, x, y, .. } => {
                name(app)?;
                click_coord(*x, *y)?;
                if *x == 0.0 {
                    *x = 0.0;
                }
                if *y == 0.0 {
                    *y = 0.0;
                }
            }
        }
        Ok(call)
    }

    /// A read of the Messages history, from the `messages` tool's `action` (`read` or `search`)
    /// and fields, all text and checked here.
    pub fn history(action: &str, with: &str, query: &str, limit: &str) -> Result<Call, String> {
        let short = |s: &str, what: &str| {
            if s.chars().count() > MAX_QUERY || s.chars().any(is_line_or_control) {
                Err(format!(
                    "`{what}` may be {MAX_QUERY} characters, on one line"
                ))
            } else {
                Ok(())
            }
        };
        short(with, "to")?;
        short(query, "query")?;
        match (action, query.is_empty()) {
            ("read", false) => return Err("`query` is for `search`; `read` has none.".into()),
            ("read", true) | ("search", false) => {}
            ("search", true) => return Err("`search` needs a `query`.".into()),
            _ => return Err("`action` must be `read` or `search`.".into()),
        }
        let limit = match limit {
            "" => DEFAULT_MESSAGES,
            n => n
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=MAX_MESSAGES).contains(n))
                .ok_or(format!("`limit` must be a number from 1 to {MAX_MESSAGES}"))?,
        };
        Ok(Call::Messages {
            query: (!query.is_empty()).then(|| query.to_owned()),
            with: (!with.is_empty()).then(|| with.to_owned()),
            limit,
        })
    }

    /// What a permission is for: the app, or `apps` for the list.
    pub fn target(&self) -> &str {
        match self {
            Call::Apps => "apps",
            Call::ActiveContext => "context",
            Call::Messages { .. } => "messages",
            Call::Selection => "selection",
            Call::Windows => "windows",
            Call::Screen { .. } => "screen",
            Call::Look { app, .. }
            | Call::Screenshot { app, .. }
            | Call::Press { app, .. }
            | Call::SetValue { app, .. }
            | Call::Type { app, .. }
            | Call::KeyChord { app, .. }
            | Call::Menu { app, .. }
            | Call::Scroll { app, .. }
            | Call::Click { app, .. } => app,
        }
    }

    /// Human-readable description of the whole action shown on permission prompts.
    pub fn describe(&self) -> String {
        match self {
            Call::Apps => "list the apps and windows".to_owned(),
            Call::ActiveContext => "read active window context".to_owned(),
            Call::Look { app, .. } => format!("look at {app}"),
            Call::Screenshot { app, .. } => format!("take a picture of {app}"),
            Call::Press { app, element, .. } => format!("press element {element} in {app}"),
            Call::SetValue {
                app,
                element,
                value,
                ..
            } => format!("set element {element} in {app} to: {value}"),
            Call::Type { app, text, .. } => format!("type into {app}: {text}"),
            Call::KeyChord {
                app,
                key,
                modifiers,
                ..
            } => {
                let chord = if modifiers.is_empty() {
                    key.clone()
                } else {
                    let mut parts: Vec<&str> = modifiers.iter().map(|m| m.as_str()).collect();
                    parts.push(key);
                    parts.join("+")
                };
                format!("press {chord} in {app}")
            }
            Call::Menu { app, path } => format!("menu {} in {app}", path.join(" > ")),
            Call::Scroll {
                app,
                element,
                dx,
                dy,
                ..
            } => match element {
                Some(n) => format!("scroll element {n} in {app} (dx={dx}, dy={dy})"),
                None => format!("scroll {app} (dx={dx}, dy={dy})"),
            },
            Call::Click {
                app, x, y, double, ..
            } => {
                let x = if *x == 0.0 { 0.0 } else { *x };
                let y = if *y == 0.0 { 0.0 } else { *y };
                if *double {
                    format!("double-click ({x}, {y}) in {app}")
                } else {
                    format!("click ({x}, {y}) in {app}")
                }
            }
            Call::Messages { .. } => "read messages".to_owned(),
            Call::Selection => "read selected text".to_owned(),
            Call::Windows => "list windows".to_owned(),
            Call::Screen { .. } => "take a picture of the screen".to_owned(),
        }
    }

    /// Title shown on a `Needs you` approval card for this desktop action.
    pub fn title(&self) -> String {
        format!("Desktop: {}", self.describe())
    }

    /// Canonical user-visible `(title, target)` pair for a parsed interactive desktop call,
    /// including optional `window` and `element` targeting so approval bindings match
    /// [`permission_target`] identically.
    pub fn risk_binding(&self) -> Option<(String, String)> {
        let app_scope = |app: &str, window: Option<u32>| match window {
            Some(w) => format!("{app} (window {w})"),
            None => app.to_owned(),
        };
        let what = match self {
            Call::Press {
                app,
                window,
                element,
            } => {
                let w = window.map(|n| n.to_string());
                let e = element.to_string();
                crate::risk::describe_desktop_action("press", app, w.as_deref(), Some(&e), "", "")?
            }
            Call::SetValue {
                app,
                window,
                element,
                value,
            } => {
                let w = window.map(|n| n.to_string());
                let e = element.to_string();
                crate::risk::describe_desktop_action(
                    "set_value",
                    app,
                    w.as_deref(),
                    Some(&e),
                    value,
                    "",
                )?
            }
            Call::Type {
                app,
                window,
                text,
                element,
            } => {
                let w = window.map(|n| n.to_string());
                let e = element.map(|n| n.to_string());
                crate::risk::describe_desktop_action(
                    "type",
                    app,
                    w.as_deref(),
                    e.as_deref(),
                    "",
                    text,
                )?
            }
            Call::KeyChord {
                app,
                window,
                key,
                modifiers,
            } => {
                let scope = app_scope(app, *window);
                let chord = if modifiers.is_empty() {
                    key.clone()
                } else {
                    let mut parts: Vec<&str> = modifiers.iter().map(|m| m.as_str()).collect();
                    parts.push(key);
                    parts.join("+")
                };
                format!("press {chord} in {scope}")
            }
            Call::Menu { app, path } => format!("menu {} in {app}", path.join(" > ")),
            Call::Scroll {
                app,
                window,
                element,
                dx,
                dy,
            } => {
                let scope = app_scope(app, *window);
                match element {
                    Some(n) => format!("scroll element {n} in {scope} (dx={dx}, dy={dy})"),
                    None => format!("scroll {scope} (dx={dx}, dy={dy})"),
                }
            }
            Call::Click {
                app,
                window,
                x,
                y,
                double,
            } => {
                let scope = app_scope(app, *window);
                let x = if *x == 0.0 { 0.0 } else { *x };
                let y = if *y == 0.0 { 0.0 } else { *y };
                if *double {
                    format!("double-click ({x}, {y}) in {scope}")
                } else {
                    format!("click ({x}, {y}) in {scope}")
                }
            }
            _ => return None,
        };
        Some((format!("Desktop: {what}"), what))
    }
}

fn modifiers_valid(mods: &[Modifier]) -> Result<(), String> {
    if mods.len() > MAX_MODIFIERS {
        return Err(format!("at most {MAX_MODIFIERS} modifiers may be combined"));
    }
    for (i, m) in mods.iter().enumerate() {
        if mods[..i].contains(m) {
            return Err(format!("duplicate modifier `{}`", m.as_str()));
        }
    }
    Ok(())
}

fn menu_path(path: &mut [String]) -> Result<(), String> {
    if path.is_empty() || path.len() > MAX_MENU_DEPTH {
        return Err(format!(
            "`path` must contain between 1 and {MAX_MENU_DEPTH} menu labels"
        ));
    }
    for segment in path.iter_mut() {
        if segment.chars().any(char::is_control) {
            return Err("menu labels cannot contain control characters".into());
        }
        let trimmed = segment.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_MENU_LABEL {
            return Err(format!(
                "each menu label must be 1 to {MAX_MENU_LABEL} characters"
            ));
        }
        *segment = trimmed.to_owned();
    }
    Ok(())
}

fn scroll_delta(dx: i32, dy: i32) -> Result<(), String> {
    if dx == 0 && dy == 0 {
        return Err("`dx` and `dy` cannot both be 0".into());
    }
    if !(-MAX_SCROLL_DELTA..=MAX_SCROLL_DELTA).contains(&dx)
        || !(-MAX_SCROLL_DELTA..=MAX_SCROLL_DELTA).contains(&dy)
    {
        return Err(format!(
            "`dx` and `dy` must be between -{MAX_SCROLL_DELTA} and {MAX_SCROLL_DELTA}"
        ));
    }
    Ok(())
}

fn click_coord(x: f64, y: f64) -> Result<(), String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("`x` and `y` must be finite numbers".into());
    }
    if !(0.0..=MAX_CLICK_COORD).contains(&x) || !(0.0..=MAX_CLICK_COORD).contains(&y) {
        return Err(format!(
            "`x` and `y` must be between 0 and {MAX_CLICK_COORD}"
        ));
    }
    Ok(())
}

fn is_line_or_control(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn name(app: &str) -> Result<(), String> {
    if app.trim().is_empty() || app.chars().count() > MAX_APP || app.chars().any(is_line_or_control)
    {
        return Err("`app` must be the name of an app, as `apps` lists it".into());
    }
    Ok(())
}

fn number(element: u32) -> Result<(), String> {
    keys::element(element)
}

fn text(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_TEXT {
        return Err(format!("the text may be {MAX_TEXT} characters"));
    }
    Ok(())
}

/// What a `Kind::Desktop` permission is for, shared between the engine (which asks) and the
/// service (which verifies before running). The whole action is the target, never cut: a grant is
/// for exactly this, and the user reads all of it.
pub fn permission_target(args: &Map<String, Value>) -> Result<String, String> {
    let arg = |key: &str| {
        args.get(key).map_or(String::new(), |v| match v {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
    };
    let opt_arg = |key: &str| match args.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => (!text.is_empty()).then(|| text.clone()),
        Some(other) => Some(other.to_string()),
    };
    let (action, app) = (arg("action"), arg("app"));
    if matches!(
        action.as_str(),
        "look"
            | "screenshot"
            | "press"
            | "set_value"
            | "type"
            | "key_chord"
            | "menu"
            | "scroll"
            | "click"
    ) && app.trim().is_empty()
    {
        return Err("`app` must be the name of an app, as `apps` lists it.".into());
    }
    let app_scope = match opt_arg("window") {
        Some(w) => format!("{app} (window {w})"),
        None => app.clone(),
    };
    let what = match action.as_str() {
        "apps" => "list the apps and windows".to_owned(),
        "context" => "read active window context".to_owned(),
        "look" => format!("look at {app_scope}"),
        "screenshot" => format!("take a picture of {app_scope}"),
        "press" => format!("press element {} in {app_scope}", arg("element")),
        "set_value" => format!(
            "set element {} in {app_scope} to: {}",
            arg("element"),
            arg("value")
        ),
        "type" => match opt_arg("element") {
            Some(e) => format!("type into element {e} in {app_scope}: {}", arg("text")),
            None => format!("type into {app_scope}: {}", arg("text")),
        },
        "key_chord" => {
            // The checks the helper's parser makes, before anyone is asked.
            let key = keys::key_name(&arg("key")).map_err(|e| format!("{e}."))?;
            let mut parts: Vec<&str> = Vec::new();
            match args.get("modifiers") {
                None | Some(Value::Null) => {}
                Some(Value::Array(mods)) => {
                    if mods.len() > 4 {
                        return Err("at most 4 modifiers may be combined.".into());
                    }
                    for m in mods {
                        let Some(s) = m.as_str() else {
                            return Err(
                                "`modifiers` must be strings: command, shift, option or control."
                                    .into(),
                            );
                        };
                        let label = match s {
                            "command" | "cmd" | "meta" => "cmd",
                            "shift" => "shift",
                            "option" | "alt" | "opt" => "option",
                            "control" | "ctrl" => "ctrl",
                            other => {
                                return Err(format!(
                                    "`{other}` is not a modifier: command, shift, option or control."
                                ));
                            }
                        };
                        if parts.contains(&label) {
                            return Err(format!("duplicate modifier `{label}`."));
                        }
                        parts.push(label);
                    }
                }
                Some(_) => {
                    return Err(
                        "`modifiers` must be a list of modifiers: command, shift, option or control."
                            .into(),
                    );
                }
            }
            keys::system_chord(&key, parts.contains(&"cmd"), parts.contains(&"shift"))
                .map_err(|e| format!("{e}."))?;
            parts.push(&key);
            format!("press {} in {app_scope}", parts.join("+"))
        }
        "menu" => {
            let Some(segments) = args.get("path").and_then(Value::as_array) else {
                return Err("`path` must be a list of 1 to 5 menu labels.".into());
            };
            if segments.is_empty() || segments.len() > 5 {
                return Err("`path` must contain between 1 and 5 menu labels.".into());
            }
            let mut labels = Vec::with_capacity(segments.len());
            for seg in segments {
                let Some(s) = seg.as_str() else {
                    return Err("each menu label must be text.".into());
                };
                if s.chars().any(char::is_control) {
                    return Err("menu labels cannot contain control characters.".into());
                }
                let trimmed = s.trim();
                if trimmed.is_empty() || trimmed.chars().count() > 120 {
                    return Err("each menu label must be 1 to 120 characters.".into());
                }
                labels.push(trimmed);
            }
            format!("menu {} in {app}", labels.join(" > "))
        }
        "scroll" => {
            let dx = args
                .get("dx")
                .and_then(Value::as_i64)
                .ok_or("`dx` must be an integer from -2000 to 2000.")?;
            let dy = args
                .get("dy")
                .and_then(Value::as_i64)
                .ok_or("`dy` must be an integer from -2000 to 2000.")?;
            if !(-2000..=2000).contains(&dx)
                || !(-2000..=2000).contains(&dy)
                || (dx == 0 && dy == 0)
            {
                return Err("`dx` and `dy` must be between -2000 and 2000 and not both 0.".into());
            }
            match args.get("element") {
                Some(Value::Number(n)) => {
                    let n = n.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
                    keys::element(n).map_err(|e| format!("{e}."))?;
                }
                None | Some(Value::Null) => {}
                Some(_) => return Err("`element` must be an element number.".into()),
            }
            match args.get("element") {
                None | Some(Value::Null) => format!("scroll {app_scope} (dx={dx}, dy={dy})"),
                Some(_) => format!(
                    "scroll element {} in {app_scope} (dx={dx}, dy={dy})",
                    arg("element")
                ),
            }
        }
        "click" => {
            let x = args
                .get("x")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && (0.0..=16_384.0).contains(v))
                .ok_or("`x` must be a finite number from 0 to 16384.")?;
            let y = args
                .get("y")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && (0.0..=16_384.0).contains(v))
                .ok_or("`y` must be a finite number from 0 to 16384.")?;
            let x = if x == 0.0 { 0.0 } else { x };
            let y = if y == 0.0 { 0.0 } else { y };
            let double = match args.get("double") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("`double` must be true or false.".into()),
            };
            if double {
                format!("double-click ({x}, {y}) in {app_scope}")
            } else {
                format!("click ({x}, {y}) in {app_scope}")
            }
        }
        other => {
            return Err(format!(
                "`{other}` is not an action: apps, context, look, screenshot, press, set_value, type, key_chord, menu, scroll or click."
            ));
        }
    };
    Ok(what)
}

/// The program file of the process `pid`, if it can be told.
#[cfg(target_os = "macos")]
pub fn pid_exe(pid: i32) -> Option<PathBuf> {
    if pid <= 0 {
        return None;
    }
    let mut path = [0u8; 4096];
    // SAFETY: the pointer and length describe `path`, and `pid` is a positive pid.
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    (n > 0 && (n as usize) <= path.len())
        .then(|| PathBuf::from(OsStr::from_bytes(&path[..n as usize])))
}

/// The process on the other end of `stream`, if it can be told.
#[cfg(target_os = "macos")]
pub fn peer_pid(stream: &UnixStream) -> Option<i32> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: valid descriptor; the pointers describe `pid` and `len`.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (rc == 0 && (len as usize) == std::mem::size_of::<libc::pid_t>() && pid > 0).then_some(pid)
}

/// The program file of the process on the other end of `stream`, if it can be told.
#[cfg(target_os = "macos")]
pub fn peer_exe(stream: &UnixStream) -> Option<PathBuf> {
    pid_exe(peer_pid(stream)?)
}

/// Whether `exe` is the service's program, which the helper obeys.
pub fn is_service(exe: &Path) -> bool {
    exe.file_name() == Some(OsStr::new("appd"))
}

/// Why the helper does nothing for an action on an element: its number is not of the helper's
/// latest reading, or that reading is of another window. Said before anything is touched, so the
/// service knows from this very text that the action was not done.
pub const LOOK_AGAIN: &str = "Nothing was done: the element number is not from the latest `look` \
                              of that window. Look at the window again.";

/// Service → helper: one call, with the id its `reply` carries back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    /// The reading that an action's element was shown from. Beside the call, not in it: a bot
    /// gives the call, and only the service says what it was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<u64>,
    #[serde(flatten)]
    pub call: Call,
}

/// Helper → service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Frame {
    /// Which of the helper's macOS permissions are granted: the first frame, then each change.
    Status {
        accessibility: bool,
        screen_recording: bool,
        full_disk_access: bool,
    },
    /// Outcome of the request `id`: `output` (text for the bot) and, for a screenshot, `png`
    /// (base64); or `error`. A `look` also has the number of its `reading`.
    Reply {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        png: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<u64>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(args: Value) -> Result<Call, String> {
        Call::parse(args.as_object().unwrap())
    }

    #[test]
    fn a_call_is_what_the_engine_sent_or_an_error() {
        assert_eq!(parse(json!({"action": "apps"})), Ok(Call::Apps));
        assert_eq!(
            parse(json!({"action": "type", "app": "TextEdit", "text": "hi", "element": 3})),
            Ok(Call::Type {
                app: "TextEdit".into(),
                window: None,
                text: "hi".into(),
                element: Some(3)
            })
        );
        for bad in [
            json!({"action": "fly"}),
            json!({"action": "look"}),
            json!({"action": "look", "app": " "}),
            json!({"action": "press", "app": "A", "element": 0}),
            json!({"action": "type", "app": "A", "text": "x".repeat(MAX_TEXT + 1)}),
            // Reading messages is the `messages` tool's, never a `desktop` action.
            json!({"action": "messages", "limit": 5}),
            // Nor Quick Ask's own: the selected text, the screen, the list of windows.
            json!({"action": "selection"}),
            json!({"action": "windows"}),
            json!({"action": "screen"}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_read_of_messages_is_checked_and_defaults_to_a_few() {
        let call = Call::history;
        let long = "x".repeat(MAX_QUERY + 1);
        assert_eq!(
            call("read", "", "", ""),
            Ok(Call::Messages {
                query: None,
                with: None,
                limit: DEFAULT_MESSAGES
            })
        );
        assert_eq!(
            call("search", "+49100", "lunch", "5"),
            Ok(Call::Messages {
                query: Some("lunch".into()),
                with: Some("+49100".into()),
                limit: 5
            })
        );
        for bad in [
            call("search", "", "", ""),
            call("read", "", "lunch", ""),
            call("read", "", "", "0"),
            call("read", "", "", "51"),
            call("read", "", "", "many"),
            call("read", &long, "", ""),
            call("read", "a\nb", "", ""),
            call("send", "", "", ""),
            call("send", "+49", "hi", ""),
            call("bogus", "", "", ""),
            call("", "", "", ""),
        ] {
            assert!(bad.is_err(), "{bad:?}");
        }
        let line = serde_json::to_string(&Request {
            id: 1,
            reading: None,
            call: call("read", "", "", "").unwrap(),
        })
        .unwrap();
        assert_eq!(line, r#"{"id":1,"action":"messages","limit":20}"#);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn single_line_desktop_and_history_fields_reject_controls_and_unicode_line_breaks() {
        for bad in [
            "a\u{000B}b",
            "a\u{000C}b",
            "a\u{0085}b",
            "a\u{2028}b",
            "a\u{2029}b",
            "a\x1bb",
        ] {
            assert!(
                parse(json!({"action": "look", "app": bad})).is_err(),
                "{bad:?}"
            );
            assert!(Call::history("read", bad, "", "").is_err(), "{bad:?}");
            assert!(Call::history("search", "", bad, "").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_peer_of_a_socket_is_told_by_its_program_file() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(peer_exe(&a), std::env::current_exe().ok());
        assert!(is_service(Path::new("/x/target/debug/appd")));
        assert!(!is_service(Path::new("/x/bate-helper")));
        assert!(!is_service(Path::new("/x/appd/other")));
    }

    #[test]
    fn a_request_is_one_flat_frame() {
        let request = Request {
            id: 7,
            reading: None,
            call: Call::SetValue {
                app: "A".into(),
                window: Some(4),
                element: 2,
                value: "v".into(),
            },
        };
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(
            line,
            r#"{"id":7,"action":"set_value","app":"A","window":4,"element":2,"value":"v"}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);
    }

    #[test]
    fn key_chord_parses_validates_roundtrips_and_describes() {
        let parsed = parse(json!({
            "action": "key_chord",
            "app": "TextEdit",
            "window": 4,
            "key": "P",
            "modifiers": ["command", "shift"]
        }))
        .unwrap();
        assert_eq!(
            parsed,
            Call::KeyChord {
                app: "TextEdit".into(),
                window: Some(4),
                key: "p".into(),
                modifiers: vec![Modifier::Command, Modifier::Shift],
            }
        );
        assert_eq!(parsed.target(), "TextEdit");
        assert_eq!(parsed.describe(), "press cmd+shift+p in TextEdit");
        assert_eq!(parsed.title(), "Desktop: press cmd+shift+p in TextEdit");

        // Modifiers default to empty and serde aliases work.
        let bare = parse(json!({
            "action": "key_chord",
            "app": "Notes",
            "key": "Return"
        }))
        .unwrap();
        assert_eq!(bare.describe(), "press return in Notes");

        let aliased = parse(json!({
            "action": "key_chord",
            "app": "Notes",
            "key": "f12",
            "modifiers": ["cmd", "alt", "ctrl"]
        }))
        .unwrap();
        assert_eq!(aliased.describe(), "press cmd+option+ctrl+f12 in Notes");

        // All punctuation keys parse.
        for key in [
            "-", "=", "[", "]", ";", "'", ",", ".", "/", "\\", "`", "0", "9",
        ] {
            assert!(
                parse(json!({"action": "key_chord", "app": "A", "key": key})).is_ok(),
                "expected key `{key}` to be valid"
            );
        }

        // Request round-trip.
        let req = Request {
            id: 11,
            reading: None,
            call: parsed,
        };
        let encoded = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), req);

        // Invalid key chords are rejected.
        for bad in [
            json!({"action": "key_chord", "key": "s", "modifiers": ["command"]}),
            json!({"action": "key_chord", "app": " ", "key": "s"}),
            json!({"action": "key_chord", "app": "A", "key": ""}),
            json!({"action": "key_chord", "app": "A", "key": " "}),
            json!({"action": "key_chord", "app": "A", "key": "s\n"}),
            json!({"action": "key_chord", "app": "A", "key": "f13"}),
            json!({"action": "key_chord", "app": "A", "key": "ab"}),
            json!({"action": "key_chord", "app": "A", "key": "€"}),
            json!({"action": "key_chord", "app": "A", "key": "s", "modifiers": ["command", "command"]}),
            json!({"action": "key_chord", "app": "A", "key": "s", "modifiers": ["command", "cmd"]}),
            json!({"action": "key_chord", "app": "A", "key": "s", "modifiers": ["super"]}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_chord_refuses_system_shortcuts() {
        for (key, modifiers) in [
            ("Space", vec!["cmd"]),
            ("tab", vec!["shift", "meta"]),
            ("q", vec!["command"]),
            ("esc", vec!["alt", "command"]),
            ("q", vec!["ctrl", "cmd"]),
            ("3", vec!["shift", "cmd"]),
            ("4", vec!["ctrl", "command", "shift"]),
            ("5", vec!["cmd", "shift"]),
        ] {
            assert!(
                parse(json!({"action": "key_chord", "app": "Notes", "key": key, "modifiers": modifiers}))
                    .is_err(),
                "expected {modifiers:?}+{key} to be refused"
            );
        }
    }

    #[test]
    fn menu_parses_validates_roundtrips_and_describes() {
        let parsed = parse(json!({
            "action": "menu",
            "app": "TextEdit",
            "path": [" File ", "Export As", "PDF"]
        }))
        .unwrap();
        assert_eq!(
            parsed,
            Call::Menu {
                app: "TextEdit".into(),
                path: vec!["File".into(), "Export As".into(), "PDF".into()],
            }
        );
        assert_eq!(parsed.target(), "TextEdit");
        assert_eq!(parsed.describe(), "menu File > Export As > PDF in TextEdit");
        assert_eq!(
            parsed.title(),
            "Desktop: menu File > Export As > PDF in TextEdit"
        );

        let req = Request {
            id: 12,
            reading: None,
            call: parsed,
        };
        let encoded = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), req);

        let too_long = "a".repeat(MAX_MENU_LABEL + 1);
        for bad in [
            json!({"action": "menu", "app": " ", "path": ["File"]}),
            json!({"action": "menu", "app": "A", "path": []}),
            json!({"action": "menu", "app": "A", "path": ["1", "2", "3", "4", "5", "6"]}),
            json!({"action": "menu", "app": "A", "path": ["File", "   "]}),
            json!({"action": "menu", "app": "A", "path": ["File", "Save\nNow"]}),
            json!({"action": "menu", "app": "A", "path": ["File", "Save\0"]}),
            json!({"action": "menu", "app": "A", "path": [too_long]}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn scroll_parses_validates_roundtrips_and_describes() {
        let win_scroll = parse(json!({
            "action": "scroll",
            "app": "Safari",
            "dx": 0,
            "dy": -120
        }))
        .unwrap();
        assert_eq!(
            win_scroll,
            Call::Scroll {
                app: "Safari".into(),
                window: None,
                element: None,
                dx: 0,
                dy: -120,
            }
        );
        assert_eq!(win_scroll.target(), "Safari");
        assert_eq!(win_scroll.describe(), "scroll Safari (dx=0, dy=-120)");
        assert_eq!(win_scroll.title(), "Desktop: scroll Safari (dx=0, dy=-120)");

        let elem_scroll = parse(json!({
            "action": "scroll",
            "app": "Safari",
            "window": 9,
            "element": 7,
            "dx": 2000,
            "dy": -2000
        }))
        .unwrap();
        assert_eq!(
            elem_scroll.describe(),
            "scroll element 7 in Safari (dx=2000, dy=-2000)"
        );

        let req = Request {
            id: 13,
            reading: None,
            call: elem_scroll,
        };
        let encoded = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), req);

        for bad in [
            json!({"action": "scroll", "app": "Safari", "dx": 0, "dy": 0}),
            json!({"action": "scroll", "app": "Safari", "dx": 2001, "dy": 0}),
            json!({"action": "scroll", "app": "Safari", "dx": 0, "dy": -2001}),
            json!({"action": "scroll", "app": "Safari", "element": 0, "dx": 0, "dy": 10}),
            json!({"action": "scroll", "app": "", "dx": 0, "dy": 10}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn click_parses_validates_roundtrips_and_describes() {
        let single = parse(json!({
            "action": "click",
            "app": "Notes",
            "x": 120.0,
            "y": 240.0
        }))
        .unwrap();
        assert_eq!(
            single,
            Call::Click {
                app: "Notes".into(),
                window: None,
                x: 120.0,
                y: 240.0,
                double: false,
            }
        );
        assert_eq!(single.target(), "Notes");
        assert_eq!(single.describe(), "click (120, 240) in Notes");
        assert_eq!(single.title(), "Desktop: click (120, 240) in Notes");

        let dbl = parse(json!({
            "action": "click",
            "app": "Notes",
            "window": 3,
            "x": 120.5,
            "y": 240.0,
            "double": true
        }))
        .unwrap();
        assert_eq!(dbl.describe(), "double-click (120.5, 240) in Notes");
        assert_eq!(dbl.title(), "Desktop: double-click (120.5, 240) in Notes");

        let req = Request {
            id: 14,
            reading: None,
            call: dbl,
        };
        let encoded = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), req);

        for bad in [
            json!({"action": "click", "app": "Notes", "x": -1.0, "y": 10.0}),
            json!({"action": "click", "app": "Notes", "x": 10.0, "y": -0.1}),
            json!({"action": "click", "app": "Notes", "x": 16_384.5, "y": 10.0}),
            json!({"action": "click", "app": "Notes", "x": 10.0, "y": 20_000.0}),
            json!({"action": "click", "app": " ", "x": 10.0, "y": 10.0}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        assert!(click_coord(f64::NAN, 10.0).is_err());
        assert!(click_coord(10.0, f64::INFINITY).is_err());
        assert!(click_coord(f64::NEG_INFINITY, 10.0).is_err());
    }

    #[test]
    fn permission_target_formats_every_desktop_action_and_rejects_bad_ones() {
        let target = |v: Value| permission_target(v.as_object().unwrap());
        assert_eq!(
            target(json!({"action": "apps"})),
            Ok("list the apps and windows".to_owned())
        );
        assert_eq!(
            target(json!({"action": "look", "app": "TextEdit"})),
            Ok("look at TextEdit".to_owned())
        );
        assert_eq!(
            target(json!({"action": "screenshot", "app": "TextEdit"})),
            Ok("take a picture of TextEdit".to_owned())
        );
        assert_eq!(
            target(json!({"action": "press", "app": "TextEdit", "element": 4})),
            Ok("press element 4 in TextEdit".to_owned())
        );
        assert_eq!(
            target(json!({"action": "set_value", "app": "TextEdit", "element": 2, "value": "hi"})),
            Ok("set element 2 in TextEdit to: hi".to_owned())
        );
        assert_eq!(
            target(json!({"action": "type", "app": "TextEdit", "text": "hello"})),
            Ok("type into TextEdit: hello".to_owned())
        );
        assert_eq!(
            target(
                json!({"action": "key_chord", "app": "TextEdit", "key": "s", "modifiers": ["command"]})
            ),
            Ok("press cmd+s in TextEdit".to_owned())
        );
        assert_eq!(
            target(json!({"action": "menu", "app": "TextEdit", "path": ["File", "Save"]})),
            Ok("menu File > Save in TextEdit".to_owned())
        );
        assert_eq!(
            target(json!({"action": "scroll", "app": "TextEdit", "dx": 0, "dy": 40})),
            Ok("scroll TextEdit (dx=0, dy=40)".to_owned())
        );
        assert_eq!(
            target(json!({"action": "click", "app": "TextEdit", "x": 10.0, "y": 20.5})),
            Ok("click (10, 20.5) in TextEdit".to_owned())
        );
        for bad in [
            json!({"action": "look"}),
            json!({"action": "look", "app": "   "}),
            json!({"action": "fly"}),
            json!({"action": "selection"}),
            json!({"action": "key_chord", "app": "TextEdit", "key": "space", "modifiers": ["command"]}),
            json!({"action": "scroll", "app": "TextEdit", "dx": 0, "dy": 0}),
            json!({"action": "click", "app": "TextEdit", "x": -1.0, "y": 0.0}),
        ] {
            assert!(target(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn active_context_parses_from_context_and_active_context_alias() {
        assert_eq!(parse(json!({"action": "context"})), Ok(Call::ActiveContext));
        assert_eq!(
            parse(json!({"action": "active_context"})),
            Ok(Call::ActiveContext)
        );
        assert_eq!(Call::ActiveContext.target(), "context");
        let req = Request {
            id: 9,
            reading: None,
            call: Call::ActiveContext,
        };
        let line = serde_json::to_string(&req).unwrap();
        assert_eq!(line, r#"{"id":9,"action":"context"}"#);
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), req);
    }

    #[test]
    fn denylist_blocks_all_builtin_password_managers_and_auth_prompts() {
        for app in [
            "1Password",
            "1password",
            "1Password 8",
            "Keychain Access",
            "KEYCHAIN ACCESS",
            "Passwords",
            "Bitwarden",
            "bitwarden",
            "KeePassXC",
            "Dashlane",
            "LastPass",
            "Enpass",
            "NordPass",
            "Proton Pass",
            "SecurityAgent",
            "CoreServicesUIAgent",
            "LocalAuthenticationUIAgent",
            "UserNotificationCenter",
        ] {
            assert!(is_sensitive_app(app, None, None), "must block app `{app}`");
        }

        for bundle in [
            "com.1password.1password",
            "com.agilebits.onepassword7",
            "com.apple.keychainaccess",
            "com.apple.Passwords",
            "com.bitwarden.desktop",
            "org.keepassxc.keepassxc",
            "com.dashlane.Dashlane",
            "com.lastpass.LastPass",
            "in.sinew.Enpass-Desktop",
            "com.nordpass.macos",
            "me.proton.pass.electron",
            "com.apple.SecurityAgent",
            "com.apple.coreservices.uiagent",
            "com.apple.LocalAuthenticationUIAgent",
            "com.apple.UserNotificationCenter",
        ] {
            assert!(
                is_sensitive_app("Unknown App", Some(bundle), None),
                "must block bundle `{bundle}`"
            );
            assert!(
                is_sensitive_app(bundle, None, None),
                "must block bundle passed as app `{bundle}`"
            );
        }
    }

    #[test]
    fn denylist_blocks_banking_and_payment_titles_without_overblocking_dev_apps() {
        for title in [
            "Online Banking - Safari",
            "Wire Transfer | My Bank",
            "Credit Card Statement - March",
            "Chase - Sign in",
            "Bank of America - Accounts",
            "Wells Fargo Online",
            "Citibank | Account Overview",
            "Capital One - Sign In",
            "Schwab — Portfolio",
            "Fidelity",
            "Fidelity Investments - Positions",
            "Vanguard - Account Summary",
            "Stripe Dashboard — Payments",
            "PayPal Checkout",
            "Bitwarden Web Vault — Google Chrome",
        ] {
            assert!(
                is_sensitive_app("Safari", Some("com.apple.Safari"), Some(title)),
                "must block banking/vault title `{title}`"
            );
        }

        // Ordinary apps and dev/code editor titles must NOT be blocked.
        for (app, bundle, title) in [
            ("Finder", Some("com.apple.finder"), Some("Downloads")),
            (
                "Terminal",
                Some("com.apple.Terminal"),
                Some("git checkout main"),
            ),
            ("Xcode", Some("com.apple.dt.Xcode"), Some("MyApp.xcodeproj")),
            (
                "Safari",
                Some("com.apple.Safari"),
                Some("The Rust Programming Language - Docs"),
            ),
            (
                "Visual Studio Code",
                Some("com.microsoft.VSCode"),
                Some("bank_test.rs — bate"),
            ),
            ("Zed", Some("dev.zed.Zed"), Some("fidelity_score.py — repo")),
            (
                "Cursor",
                Some("com.todesktop.editor"),
                Some("fidelity.rs — src"),
            ),
            (
                "Visual Studio Code",
                Some("com.microsoft.VSCode"),
                Some("stripe_webhook.rs — backend"),
            ),
            (
                "Visual Studio Code",
                Some("com.microsoft.VSCode"),
                Some("paypal_mock.json"),
            ),
            (
                "Terminal",
                Some("com.apple.Terminal"),
                Some("cargo test -- checkout.rs"),
            ),
            (
                "Safari",
                Some("com.apple.Safari"),
                Some("High Fidelity Audio Guide"),
            ),
        ] {
            assert!(
                !is_sensitive_app(app, bundle, title),
                "must NOT block ordinary app `{app}` with title `{title:?}`"
            );
        }
    }

    #[test]
    fn extra_local_denylist_extends_and_never_weakens_builtins() {
        let extra = Denylist::with_extras([
            "# comment line",
            "  ",
            "Secret Corp Vault",
            "com.corp.internal-vault.*",
            "title:Payroll Portal",
        ]);
        // Built-ins remain enforced.
        assert!(extra.is_sensitive_app("1Password", None, None));
        assert!(extra.is_sensitive_app("Safari", None, Some("Wire Transfer")));
        // User extras are also enforced (case-insensitive).
        assert!(extra.is_sensitive_app("secret corp vault", None, None));
        assert!(extra.is_sensitive_app("OtherApp", Some("com.corp.internal-vault.desktop"), None));
        assert!(extra.is_sensitive_app(
            "Safari",
            Some("com.apple.Safari"),
            Some("Q4 Payroll Portal — HR")
        ));
        // Ordinary apps remain allowed.
        assert!(!extra.is_sensitive_app("TextEdit", Some("com.apple.TextEdit"), Some("Notes")));

        // Loading from a local file in a temp home directory works cleanly.
        let dir = std::env::temp_dir().join(format!("proto-denylist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(DENYLIST_FILE),
            "# local only\nMyLocalVault\ncom.example.secret.*\ntitle:Tax Return 2026\n",
        )
        .unwrap();
        let loaded = Denylist::load_local(&dir);
        assert!(loaded.is_sensitive_app("MyLocalVault", None, None));
        assert!(loaded.is_sensitive_app("App", Some("com.example.secret.app"), None));
        assert!(loaded.is_sensitive_app("Preview", None, Some("Tax Return 2026.pdf")));
        assert!(loaded.is_sensitive_app("Keychain Access", None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf8_truncation_and_active_context_caps_hold_for_multibyte_payloads() {
        // Multi-byte Unicode payload exceeding MAX_TREE_BYTES.
        let giant = "日本語🚀é—".repeat(10_000);
        assert!(giant.len() > MAX_TREE_BYTES);
        let (cut, truncated) = truncate_utf8_bytes(&giant, MAX_TREE_BYTES);
        assert!(truncated);
        assert!(cut.len() <= MAX_TREE_BYTES);
        assert!(cut.ends_with(TRUNCATED_MARKER));
        assert!(std::str::from_utf8(cut.as_bytes()).is_ok());

        // Short payload is untouched.
        let (same, truncated) = truncate_utf8_bytes("hello", MAX_TREE_BYTES);
        assert!(!truncated);
        assert_eq!(same, "hello");

        // ActiveContext serialized JSON strictly obeys MAX_CONTEXT_BYTES even with JSON-escaped
        // quotes and multi-byte Unicode.
        let giant_quoted = format!("\"日本語🚀\\\"{}\"", "é".repeat(20_000));
        let ctx = ActiveContext {
            app: Some("TextEdit".into()),
            bundle_id: Some("com.apple.TextEdit".into()),
            title: Some("Notes".into()),
            ax_summary: giant_quoted,
            truncated: false,
            permissions: Permissions {
                accessibility: true,
                screen_recording: true,
            },
            permission_missing: None,
            guidance: None,
        };
        let json = ctx.to_bounded_json();
        assert!(json.len() <= MAX_CONTEXT_BYTES, "len={}", json.len());
        let parsed: ActiveContext = serde_json::from_str(&json).unwrap();
        assert!(parsed.truncated);
        assert!(parsed.ax_summary.contains("[truncated]"));
        assert_eq!(parsed.app.as_deref(), Some("TextEdit"));
        assert_eq!(parsed.bundle_id.as_deref(), Some("com.apple.TextEdit"));
    }

    #[test]
    fn permission_fallback_reports_missing_permissions_and_guidance() {
        let both_missing = ActiveContext::permission_fallback(
            Some("TextEdit".into()),
            Some("com.apple.TextEdit".into()),
            None,
            Permissions {
                accessibility: false,
                screen_recording: false,
            },
        );
        assert_eq!(
            both_missing.permission_missing.as_deref(),
            Some("accessibility, screen_recording")
        );
        assert!(
            both_missing
                .guidance
                .as_deref()
                .unwrap()
                .contains("Accessibility")
        );
        assert!(both_missing.ax_summary.is_empty());

        let ax_only_missing = ActiveContext::permission_fallback(
            Some("TextEdit".into()),
            Some("com.apple.TextEdit".into()),
            Some("Untitled".into()),
            Permissions {
                accessibility: false,
                screen_recording: true,
            },
        );
        assert_eq!(
            ax_only_missing.permission_missing.as_deref(),
            Some("accessibility")
        );
        assert!(
            ax_only_missing
                .guidance
                .as_deref()
                .unwrap()
                .contains("Accessibility")
        );
    }

    #[test]
    fn risk_binding_includes_optional_window_and_element() {
        let bare = Call::Type {
            app: "Slack".into(),
            window: None,
            text: "hi\n".into(),
            element: None,
        };
        assert_eq!(
            bare.risk_binding(),
            Some((
                "Desktop: type into Slack: hi\n".into(),
                "type into Slack: hi\n".into(),
            ))
        );

        let with_window = Call::Type {
            app: "Slack".into(),
            window: Some(12),
            text: "hi\n".into(),
            element: None,
        };
        assert_eq!(
            with_window.risk_binding(),
            Some((
                "Desktop: type into Slack (window 12): hi\n".into(),
                "type into Slack (window 12): hi\n".into(),
            ))
        );

        let with_both = Call::Type {
            app: "Slack".into(),
            window: Some(12),
            text: "hi\n".into(),
            element: Some(5),
        };
        assert_eq!(
            with_both.risk_binding(),
            Some((
                "Desktop: type into element 5 in Slack (window 12): hi\n".into(),
                "type into element 5 in Slack (window 12): hi\n".into(),
            ))
        );
        assert_ne!(bare.risk_binding(), with_window.risk_binding());
        assert_ne!(with_window.risk_binding(), with_both.risk_binding());

        let press_win = Call::Press {
            app: "Mail".into(),
            window: Some(3),
            element: 7,
        };
        assert_eq!(
            press_win.risk_binding(),
            Some((
                "Desktop: press element 7 in Mail (window 3)".into(),
                "press element 7 in Mail (window 3)".into(),
            ))
        );

        let set_win = Call::SetValue {
            app: "Mail".into(),
            window: Some(3),
            element: 7,
            value: "secret".into(),
        };
        assert_eq!(
            set_win.risk_binding(),
            Some((
                "Desktop: set element 7 in Mail (window 3) to: secret".into(),
                "set element 7 in Mail (window 3) to: secret".into(),
            ))
        );

        let chord = Call::KeyChord {
            app: "Slack".into(),
            window: Some(2),
            key: "return".into(),
            modifiers: vec![Modifier::Command],
        };
        assert_eq!(
            chord.risk_binding(),
            Some((
                "Desktop: press cmd+return in Slack (window 2)".into(),
                "press cmd+return in Slack (window 2)".into(),
            ))
        );

        let menu = Call::Menu {
            app: "Mail".into(),
            path: vec!["Message".into(), "Send".into()],
        };
        assert_eq!(
            menu.risk_binding(),
            Some((
                "Desktop: menu Message > Send in Mail".into(),
                "menu Message > Send in Mail".into(),
            ))
        );

        let scroll = Call::Scroll {
            app: "Safari".into(),
            window: Some(4),
            element: Some(3),
            dx: 0,
            dy: -120,
        };
        assert_eq!(
            scroll.risk_binding(),
            Some((
                "Desktop: scroll element 3 in Safari (window 4) (dx=0, dy=-120)".into(),
                "scroll element 3 in Safari (window 4) (dx=0, dy=-120)".into(),
            ))
        );

        let click = Call::Click {
            app: "System Settings".into(),
            window: Some(1),
            x: 120.0,
            y: 240.5,
            double: true,
        };
        assert_eq!(
            click.risk_binding(),
            Some((
                "Desktop: double-click (120, 240.5) in System Settings (window 1)".into(),
                "double-click (120, 240.5) in System Settings (window 1)".into(),
            ))
        );

        assert_eq!(Call::Apps.risk_binding(), None);
        assert_eq!(
            Call::Look {
                app: "Mail".into(),
                window: Some(3),
            }
            .risk_binding(),
            None
        );
    }
}
