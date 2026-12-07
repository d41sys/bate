//! The helper app's protocol: what the service asks of `Bate Helper` and what it answers, as
//! frames over the helper's socket. The rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ffi::OsStr;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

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
/// Highest element number a window's tree lists.
const MAX_ELEMENT: u32 = 10_000;
/// Most messages one `messages` call returns, and how many it returns without a `limit`.
pub const MAX_MESSAGES: u32 = 50;
pub const DEFAULT_MESSAGES: u32 = 20;
/// Most characters of a search or of a person's address.
const MAX_QUERY: usize = 200;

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
        let call: Call = serde_json::from_value(Value::Object(args.clone()))
            .map_err(|e| format!("not a desktop action: {e}"))?;
        match &call {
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
        }
        Ok(call)
    }

    /// A read of the Messages history, from the `messages` tool's `action` (`read` or `search`)
    /// and fields, all text and checked here.
    pub fn history(action: &str, with: &str, query: &str, limit: &str) -> Result<Call, String> {
        let short = |s: &str, what: &str| match s.chars().count() > MAX_QUERY
            || s.chars().any(char::is_control)
        {
            true => Err(format!(
                "`{what}` may be {MAX_QUERY} characters, on one line"
            )),
            false => Ok(()),
        };
        short(with, "to")?;
        short(query, "query")?;
        match (action, query.is_empty()) {
            ("search", true) => return Err("`search` needs a `query`.".into()),
            ("read", false) => return Err("`query` is for `search`; `read` has none.".into()),
            _ => {}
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
            | Call::Type { app, .. } => app,
        }
    }
}

fn name(app: &str) -> Result<(), String> {
    if app.trim().is_empty() || app.chars().count() > MAX_APP || app.chars().any(char::is_control) {
        return Err("`app` must be the name of an app, as `apps` lists it".into());
    }
    Ok(())
}

fn number(element: u32) -> Result<(), String> {
    match element {
        1..=MAX_ELEMENT => Ok(()),
        _ => Err("`element` must be the number of an element that `look` listed".into()),
    }
}

fn text(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_TEXT {
        return Err(format!("the text may be {MAX_TEXT} characters"));
    }
    Ok(())
}

/// The program file of the process `pid`, if it can be told.
pub fn pid_exe(pid: i32) -> Option<PathBuf> {
    if pid <= 0 {
        return None;
    }
    let mut path = [0u8; 4096];
    // SAFETY: the pointer and length describe `path`.
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    (n > 0).then(|| PathBuf::from(OsStr::from_bytes(&path[..n as usize])))
}

/// The program file of the process on the other end of `stream`, if it can be told.
pub fn peer_exe(stream: &UnixStream) -> Option<PathBuf> {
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
    (rc == 0).then(|| pid_exe(pid)).flatten()
}

/// Whether `exe` is the service's program, which the helper obeys.
pub fn is_service(exe: &Path) -> bool {
    exe.file_name() == Some(OsStr::new("appd"))
}

/// Service → helper: one call, with the id its `reply` carries back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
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
    /// (base64); or `error`.
    Reply {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        png: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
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
        ] {
            assert!(bad.is_err(), "{bad:?}");
        }
        let line = serde_json::to_string(&Request {
            id: 1,
            call: call("read", "", "", "").unwrap(),
        })
        .unwrap();
        assert_eq!(line, r#"{"id":1,"action":"messages","limit":20}"#);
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
    fn active_context_parses_from_context_and_active_context_alias() {
        assert_eq!(parse(json!({"action": "context"})), Ok(Call::ActiveContext));
        assert_eq!(
            parse(json!({"action": "active_context"})),
            Ok(Call::ActiveContext)
        );
        assert_eq!(Call::ActiveContext.target(), "context");
        let req = Request {
            id: 9,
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
}
