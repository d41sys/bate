//! Deterministic, fail-closed classification for irreversible high-risk browser and desktop
//! actions. Any action classified as `Some(RiskSummary)` always requires explicit one-shot human
//! approval, regardless of `Level::Always` or prior grants.

use crate::browser::{PageToolHints, page_origin, parse_page_tool_claims};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// High-risk irreversible action category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskCategory {
    Payment,
    Delete,
    ExternalSend,
    SensitiveSubmit,
}

impl RiskCategory {
    /// Human-readable badge label for approval cards.
    pub const fn label(self) -> &'static str {
        match self {
            RiskCategory::Payment => "Payment",
            RiskCategory::Delete => "Delete",
            RiskCategory::ExternalSend => "External send",
            RiskCategory::SensitiveSubmit => "Sensitive action",
        }
    }

    /// Lowercase noun phrase for blocked-action messages, avoiding redundant "action action".
    pub const fn action_phrase(self) -> &'static str {
        match self {
            RiskCategory::Payment => "payment action",
            RiskCategory::Delete => "delete action",
            RiskCategory::ExternalSend => "external send",
            RiskCategory::SensitiveSubmit => "sensitive action",
        }
    }

    /// Plain-language explanation of the irreversible impact shown on approval cards.
    pub const fn default_impact(self) -> &'static str {
        match self {
            RiskCategory::Payment => {
                "May charge money, authorize a transfer, or complete a purchase. This cannot be undone."
            }
            RiskCategory::Delete => {
                "May permanently delete data, revoke access, or close an account. This cannot be undone."
            }
            RiskCategory::ExternalSend => {
                "May send a message, publish content, or trigger a live release externally. This cannot be undone."
            }
            RiskCategory::SensitiveSubmit => {
                "May submit or change settings on a sensitive financial, billing, security, or admin site. This cannot be undone."
            }
        }
    }
}

/// Structured high-risk metadata attached to approval cards and enforced at the service boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskSummary {
    pub category: RiskCategory,
    pub action: String,
    pub target: String,
    pub impact: String,
}

/// Last known browser page snapshot (URL, title, and numbered elements from `look` / actions).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserContext {
    pub url: String,
    pub title: String,
    pub elements: BTreeMap<u32, String>,
    /// What pages claim about their tools, by (origin, tool name), from the last page tool
    /// listings. A claim only ever adds caution.
    pub claims: BTreeMap<(String, String), PageToolHints>,
}

/// Most (origin, tool) claims one context keeps.
const MAX_CLAIMS: usize = 512;

impl BrowserContext {
    /// Takes in what a browser action returned: a page read replaces the page (the claims of
    /// earlier page tool listings stay), a page tool listing replaces the claims of its origin.
    pub fn update(slot: &mut Option<BrowserContext>, output: &str) {
        if let Some(mut ctx) = Self::from_output(output) {
            if let Some(prev) = slot.take() {
                ctx.claims = prev.claims;
            }
            *slot = Some(ctx);
        } else if let Some((origin, listed)) = parse_page_tool_claims(output) {
            let ctx = slot.get_or_insert_with(BrowserContext::default);
            ctx.claims.retain(|(o, _), _| *o != origin);
            // Make room by dropping other origins' claims one by one, never all of them.
            while ctx.claims.len() + listed.len().min(MAX_CLAIMS) > MAX_CLAIMS {
                ctx.claims.pop_first();
            }
            for (name, hints) in listed.into_iter().take(MAX_CLAIMS) {
                ctx.claims.insert((origin.clone(), name), hints);
            }
        }
    }

    /// Takes in what came of an action: `output` is what it returned, none when it failed. With
    /// `unread` the tab may show another page than the one read, so there is none any more.
    pub fn after(slot: &mut Option<BrowserContext>, unread: bool, output: Option<&str>) {
        if unread {
            if let Some(ctx) = slot {
                *ctx = BrowserContext {
                    claims: std::mem::take(&mut ctx.claims),
                    ..BrowserContext::default()
                };
            }
        } else if let Some(output) = output {
            Self::update(slot, output);
        }
    }

    /// True when the page at this context's address claims that its tool `name` is consequential.
    fn claims_consequential(&self, name: &str) -> bool {
        page_origin(&self.url).is_some_and(|origin| {
            self.claims
                .get(&(origin, name.to_owned()))
                .is_some_and(|hints| hints.consequential)
        })
    }

    /// Parses the formatted text returned by the browser (`Title: ...\nAddress: ...\n...\nElements:\n...`).
    pub fn from_output(output: &str) -> Option<Self> {
        let mut lines = output.lines();
        let title = lines.next()?.strip_prefix("Title: ")?.trim().to_owned();
        let url = lines.next()?.strip_prefix("Address: ")?.trim().to_owned();
        let mut elements = BTreeMap::new();
        let mut in_elements = false;
        for line in lines {
            if line.trim() == "Elements:" {
                in_elements = true;
                continue;
            }
            if !in_elements {
                continue;
            }
            if let Some((num, desc)) = parse_numbered_element(line) {
                elements.insert(num, desc);
            }
        }
        Some(BrowserContext {
            url,
            title,
            elements,
            claims: BTreeMap::new(),
        })
    }

    /// Returns the raw element description (e.g. `button "Place order"`) for element `n`.
    pub fn element_desc(&self, n: u32) -> Option<&str> {
        self.elements.get(&n).map(String::as_str)
    }
}

/// The pages an engine was last shown, one for each browser profile of its bot: an action is
/// judged by the page of the profile it is done in.
#[derive(Debug)]
pub struct BrowserPages {
    /// The profile of an action that names none.
    active: String,
    pages: BTreeMap<String, BrowserContext>,
}

impl Default for BrowserPages {
    fn default() -> Self {
        BrowserPages {
            active: crate::browser::DEFAULT_PROFILE.to_owned(),
            pages: BTreeMap::new(),
        }
    }
}

impl BrowserPages {
    /// The page the action `args` would be done on, if it was read.
    pub fn of(&self, args: &Map<String, Value>) -> Option<&BrowserContext> {
        self.page(&crate::browser::profile_of(args, &self.active)?)
    }

    /// The page last read in `profile`.
    pub fn page(&self, profile: &str) -> Option<&BrowserContext> {
        self.pages.get(profile)
    }

    /// The service says which profile is the bot's own now. With another one its browsers were
    /// started anew.
    pub fn set_active(&mut self, active: &str) {
        if self.active != active {
            self.active = active.to_owned();
            self.pages.clear();
        }
    }

    /// Takes in what came of the action `args` (see [`BrowserContext::after`]).
    pub fn after(&mut self, args: &Map<String, Value>, output: Option<&str>) {
        let Some(profile) = crate::browser::profile_of(args, &self.active) else {
            return;
        };
        let action = args.get("action").and_then(Value::as_str).unwrap_or("");
        let unread = crate::browser::leaves_page_unread(action);
        self.put(&profile, unread, output);
    }

    /// [`BrowserContext::after`] for the page of `profile`.
    pub fn put(&mut self, profile: &str, unread: bool, output: Option<&str>) {
        let mut slot = self.pages.remove(profile);
        BrowserContext::after(&mut slot, unread, output);
        if let Some(page) = slot {
            self.pages.insert(profile.to_owned(), page);
        }
    }
}

/// Last known accessibility snapshot of one desktop app window (from `desktop` `look`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopContext {
    pub app: String,
    /// The window's id, as an action's `window` names it.
    pub window: u32,
    pub window_title: String,
    pub elements: BTreeMap<u32, String>,
    /// The number the helper gave this reading: an action on one of `elements` is sent with it.
    pub reading: Option<u64>,
}

impl DesktopContext {
    /// Parses the formatted accessibility tree returned by the helper (`App: window 5 "Title"\n[1] ...`).
    pub fn from_output(output: &str, reading: Option<u64>) -> Option<Self> {
        let mut lines = output.lines();
        let header = lines.next()?;
        let (app, rest) = header.split_once(": window ")?;
        let app = app.trim().to_owned();
        if app.is_empty() {
            return None;
        }
        let window = rest.split_whitespace().next()?.parse().ok()?;
        let window_title = rest
            .split_once('"')
            .and_then(|(_, tail)| tail.rsplit_once('"').map(|(t, _)| t))
            .unwrap_or("")
            .trim()
            .to_owned();
        let mut elements = BTreeMap::new();
        for line in lines {
            if let Some((num, desc)) = parse_numbered_element(line) {
                elements.insert(num, desc);
            }
        }
        Some(DesktopContext {
            app,
            window,
            window_title,
            elements,
            reading,
        })
    }

    /// Returns the raw element description (e.g. `Button "Send"`) for element `n`.
    pub fn element_desc(&self, n: u32) -> Option<&str> {
        self.elements.get(&n).map(String::as_str)
    }
}

fn parse_numbered_element(line: &str) -> Option<(u32, String)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix('[')?;
    let (num_str, desc) = rest.split_once(']')?;
    let num = num_str.parse::<u32>().ok()?;
    Some((num, desc.trim().to_owned()))
}

/// Extracts the quoted label from an element description like `button "Place order"`, or falls back
/// to the full description if no quotes are present.
fn extract_element_label(desc: &str) -> &str {
    if let Some((_, after_open)) = desc.split_once('"')
        && let Some((inside, _)) = after_open.rsplit_once('"')
    {
        return inside.trim();
    }
    desc.trim()
}

/// Returns true when an authoritative browser/accessibility snapshot describes a reading link
/// (`link "..."` / `Link "..."`) rather than a button or form control.
fn is_link_element(desc: Option<&str>) -> bool {
    let Some(desc) = desc else {
        return false;
    };
    let role = desc
        .split_once('"')
        .map(|(head, _)| head)
        .unwrap_or(desc)
        .trim();
    role.eq_ignore_ascii_case("link")
}

/// Classifies a browser action deterministically.
///
/// Harmless read-only actions (`look`, `open`, `scroll`, `back`, `forward`, `reload`, `wait`,
/// `wait_for`, `screenshot`, `tabs`, `page_watch_hash`, `page_tools`, non-Enter key presses,
/// non-submitting typing or `vault_fill`, dropdown selection) return `None`.
///
/// State-changing actions (`click`, `click_at`, `hover`, `type`/`vault_fill` with `submit: true`,
/// `press` with `Enter`, `call_page_tool`) are checked against payment, delete, external-send,
/// and sensitive-domain rules after Unicode and punctuation normalization. `ctx` is the page of the
/// profile the action is done in; while that page is not known, each of them is asked about.
pub fn classify_browser_action(
    args: &Map<String, Value>,
    ctx: Option<&BrowserContext>,
) -> Option<RiskSummary> {
    let action_name = args.get("action").and_then(Value::as_str)?;
    let submit = args.get("submit").and_then(Value::as_bool).unwrap_or(false);
    let is_submit_type = (action_name == "type" || action_name == "vault_fill") && submit;
    let is_enter_press = action_name == "press"
        && args
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(|k| k.eq_ignore_ascii_case("enter"));
    let is_click = action_name == "click";
    let is_click_at = action_name == "click_at";
    let is_hover = action_name == "hover";
    let is_call_page_tool = action_name == "call_page_tool";

    if !is_click
        && !is_click_at
        && !is_hover
        && !is_submit_type
        && !is_enter_press
        && !is_call_page_tool
    {
        return None;
    }

    let element_num = args
        .get("element")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());

    // Derive element role/label and current URL strictly from the authoritative BrowserContext
    // observed by the service: untrusted `args["label"]` / `args["url"]` must never override it
    // on element-targeted actions (`click`, `click_at`, `hover`, `type`, `vault_fill`, `press`).
    // For `call_page_tool`, the invoked page tool `name` is the action itself.
    let ctx_element_desc = element_num.and_then(|n| ctx.and_then(|c| c.element_desc(n)));
    let element_label = if is_call_page_tool {
        args.get("name").and_then(Value::as_str).unwrap_or("")
    } else {
        ctx_element_desc.map(extract_element_label).unwrap_or("")
    };
    let is_link = !is_call_page_tool && is_link_element(ctx_element_desc);

    let page_url = ctx
        .map(|c| c.url.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let page_title = ctx.map(|c| c.title.as_str()).unwrap_or("");

    let typed_text = if action_name == "type" && submit {
        args.get("text").and_then(Value::as_str).unwrap_or("")
    } else {
        ""
    };

    // A page tool is judged on its name and on every key and text its arguments carry: a harmless
    // name must not hide `{"action": "delete account"}`.
    let class_label;
    let norm_label = if is_call_page_tool {
        let mut text = element_label.to_owned();
        push_camel_words(element_label, &mut text);
        if let Some(arguments) = args.get("arguments") {
            collect_argument_text(arguments, &mut text);
        }
        class_label = text;
        Normalized::from_str(&class_label)
    } else {
        Normalized::from_str(element_label)
    };
    let norm_typed = Normalized::from_str(typed_text);
    let url_info = UrlInfo::parse(page_url);
    let norm_title = Normalized::from_str(page_title);

    let safe_nav_cancel =
        (is_click || is_hover) && !element_label.is_empty() && is_safe_cancel_label(&norm_label);

    // 1. Payment (label or payment/checkout/billing URL).
    let category = if matches_payment_label(&norm_label)
        || ((is_submit_type || is_enter_press)
            && matches_payment_submit_context(&norm_label, &norm_title, &url_info))
        || (!safe_nav_cancel && url_info.is_payment_url())
    {
        Some(RiskCategory::Payment)
    }
    // 2. Delete / irreversible account or data destruction.
    else if matches_delete_label(&norm_label)
        || (action_name == "type" && submit && matches_delete_label(&norm_typed))
        || ((is_submit_type || is_enter_press)
            && matches_delete_context(&norm_label, &norm_title, &url_info))
    {
        Some(RiskCategory::Delete)
    }
    // 3. External send / publish / post / deploy / merge.
    else if matches_external_send_label(&norm_label, is_link)
        || ((is_submit_type || is_enter_press)
            && matches_external_send_context(&norm_label, &norm_title, &url_info, is_link))
    {
        Some(RiskCategory::ExternalSend)
    }
    // 4. Sensitive domain or security/admin/billing/IAM submit or click.
    else if !safe_nav_cancel && url_info.is_sensitive_url() {
        Some(RiskCategory::SensitiveSubmit)
    } else {
        None
    };
    // 5. A page tool the page itself marks consequential: asked about every time. The mark can
    // only add this question; a read-only mark is never read here.
    let claimed = is_call_page_tool
        && ctx.is_some_and(|c| {
            c.claims_consequential(
                args.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim(),
            )
        });
    // 6. A page that was not read: nothing says what the action does there.
    let unknown = page_url.is_empty();
    let impact = match category {
        Some(category) => category.default_impact(),
        None if claimed => CLAIMED_CONSEQUENTIAL_IMPACT,
        None => UNKNOWN_PAGE_IMPACT,
    };
    let category = category.or((claimed || unknown).then_some(RiskCategory::SensitiveSubmit))?;

    let action_desc = format_browser_action_desc(action_name, element_num, element_label);
    let mut target = format_url_target(page_url, &url_info);
    if let Some(profile) = crate::browser::named_profile(args) {
        target.push_str(&format!(" (browser profile {profile})"));
    }
    Some(RiskSummary {
        category,
        action: action_desc,
        target,
        impact: impact.to_owned(),
    })
}

/// What the card of an action says that is asked about because its page was not read.
pub const UNKNOWN_PAGE_IMPACT: &str = "Bate has not read the page this is done on, so it cannot say what it does. It may change something that cannot be undone.";

const CLAIMED_CONSEQUENTIAL_IMPACT: &str =
    "The page says this tool has real effects. It may change something that cannot be undone.";

/// Adds `name` once more as the words it is made of, when it is written like `sendInvoice`.
fn push_camel_words(name: &str, out: &mut String) {
    let letters: Vec<char> = name.chars().collect();
    let begins = |i: usize| {
        let (before, this) = (letters[i - 1], letters[i]);
        this.is_uppercase()
            && (before.is_lowercase()
                || before.is_numeric()
                || (before.is_uppercase() && letters.get(i + 1).is_some_and(|c| c.is_lowercase())))
    };
    if !(1..letters.len()).any(begins) {
        return;
    }
    out.push(' ');
    for (i, letter) in letters.iter().enumerate() {
        if i > 0 && begins(i) {
            out.push(' ');
        }
        out.push(*letter);
    }
}

/// Appends every object key and string value of `value` to `out`, space separated. The arguments
/// are already bounded (`MAX_PAGE_TOOL_ARGS_BYTES`) by the caller.
fn collect_argument_text(value: &Value, out: &mut String) {
    match value {
        Value::String(s) => {
            out.push(' ');
            out.push_str(s);
        }
        Value::Array(items) => items.iter().for_each(|v| collect_argument_text(v, out)),
        Value::Object(map) => {
            for (k, v) in map {
                out.push(' ');
                out.push_str(k);
                push_camel_words(k, out);
                collect_argument_text(v, out);
            }
        }
        _ => {}
    }
}

/// Classifies a desktop action deterministically.
///
/// Harmless read-only or scroll navigation actions (`apps`, `context`, `look`, `screenshot`,
/// `scroll`) return `None`.
/// Interactive actions (`press`, `type`, `set_value`, `key_chord`, `menu`, `click`) are checked
/// against payment, delete, external-send, and sensitive-app rules after Unicode and punctuation
/// normalization.
pub fn classify_desktop_action(
    args: &Map<String, Value>,
    ctx: Option<&DesktopContext>,
) -> Option<RiskSummary> {
    let action_name = args.get("action").and_then(Value::as_str)?;
    if matches!(
        action_name,
        "apps" | "context" | "look" | "screenshot" | "scroll"
    ) {
        return None;
    }
    if !matches!(
        action_name,
        "press" | "type" | "set_value" | "key_chord" | "menu" | "click"
    ) {
        return None;
    }

    let app = args
        .get("app")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ctx.map(|c| c.app.as_str()).filter(|s| !s.is_empty()))
        .unwrap_or("");

    let element_num = args
        .get("element")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());

    // Derive element role/label strictly from the authoritative DesktopContext observed by the
    // service: untrusted `args["label"]` must never override it.
    let ctx_element_desc = element_num.and_then(|n| ctx.and_then(|c| c.element_desc(n)));
    let element_label = ctx_element_desc.map(extract_element_label).unwrap_or("");
    let is_link = is_link_element(ctx_element_desc);
    let window_title = ctx.map(|c| c.window_title.as_str()).unwrap_or("");

    let typed_or_value = match action_name {
        "type" => args.get("text").and_then(Value::as_str).unwrap_or(""),
        "set_value" => args.get("value").and_then(Value::as_str).unwrap_or(""),
        _ => "",
    };
    let submits_newline =
        action_name == "type" && (typed_or_value.contains('\n') || typed_or_value.contains('\r'));

    let key_name = if action_name == "key_chord" {
        args.get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    } else {
        ""
    };
    let is_return_chord = action_name == "key_chord"
        && (key_name.eq_ignore_ascii_case("return") || key_name.eq_ignore_ascii_case("enter"));
    let has_chord_modifier = action_name == "key_chord"
        && args
            .get("modifiers")
            .and_then(Value::as_array)
            .is_some_and(|m| !m.is_empty());
    let is_delete_chord = action_name == "key_chord"
        && has_chord_modifier
        && (key_name.eq_ignore_ascii_case("delete")
            || key_name.eq_ignore_ascii_case("backspace")
            || key_name.eq_ignore_ascii_case("forwarddelete"));

    let menu_segments: Vec<&str> = if action_name == "menu" {
        args.get("path")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let menu_joined = menu_segments.join(" > ");
    let menu_leaf = menu_segments.last().copied().unwrap_or("");

    let norm_label = Normalized::from_str(element_label);
    let norm_app = Normalized::from_str(app);
    let norm_window = Normalized::from_str(window_title);
    let norm_text = Normalized::from_str(typed_or_value);
    let norm_menu = Normalized::from_str(&menu_joined);
    let norm_menu_leaf = Normalized::from_str(menu_leaf);

    let is_press = action_name == "press";
    let is_menu = action_name == "menu";
    let is_click = action_name == "click";
    let is_key_chord = action_name == "key_chord";
    let safe_cancel = (is_press && !element_label.is_empty() && is_safe_cancel_label(&norm_label))
        || (is_menu && !menu_leaf.is_empty() && is_safe_cancel_label(&norm_menu_leaf));
    let sensitive_context =
        is_sensitive_desktop_app(&norm_app) || matches_sensitive_window(&norm_window);

    let category = if (is_press && matches_payment_label(&norm_label))
        || (is_menu && matches_payment_label(&norm_menu))
    {
        Some(RiskCategory::Payment)
    } else if (is_press && matches_delete_label(&norm_label))
        || (is_menu && matches_delete_label(&norm_menu))
        || (is_terminal_app(&norm_app) && matches_destructive_shell(&norm_text))
        || (is_delete_chord && sensitive_context)
    {
        Some(RiskCategory::Delete)
    } else if (is_press && matches_external_send_label(&norm_label, is_link))
        || (is_menu && matches_external_send_label(&norm_menu, false))
        || ((submits_newline || is_return_chord) && is_messaging_app(&norm_app))
    {
        Some(RiskCategory::ExternalSend)
    } else if !safe_cancel
        && sensitive_context
        && (is_press
            || submits_newline
            || action_name == "set_value"
            || is_key_chord
            || is_menu
            || is_click)
    {
        Some(RiskCategory::SensitiveSubmit)
    } else {
        None
    }?;

    let action_desc = match action_name {
        "press" if !element_label.is_empty() => format!("Press \"{}\"", clip_label(element_label)),
        "press" => match element_num {
            Some(n) => format!("Press element {n}"),
            None => "Press element".to_owned(),
        },
        "type" => format!("Type into {}", if app.is_empty() { "app" } else { app }),
        "set_value" if !element_label.is_empty() => {
            format!("Set \"{}\"", clip_label(element_label))
        }
        "set_value" => match element_num {
            Some(n) => format!("Set element {n}"),
            None => "Set value".to_owned(),
        },
        "key_chord" if !key_name.is_empty() => format!("Press key `{}`", clip_label(key_name)),
        "key_chord" => "Press key chord".to_owned(),
        "menu" if !menu_joined.is_empty() => format!("Menu \"{}\"", clip_label(&menu_joined)),
        "menu" => "Choose menu item".to_owned(),
        "click" => format!("Click in {}", if app.is_empty() { "app" } else { app }),
        _ => action_name.to_owned(),
    };

    let target = if !app.is_empty() && !window_title.is_empty() {
        format!("{app} — {}", clip_label(window_title))
    } else if !app.is_empty() {
        app.to_owned()
    } else {
        "Desktop".to_owned()
    };

    Some(RiskSummary {
        category,
        action: action_desc,
        target,
        impact: category.default_impact().to_owned(),
    })
}

/// Canonical user-visible desktop action phrase shared by `agentcore` (approval card title and
/// target) and `appd` (high-risk approval binding) so both sides always match, including optional
/// `window` and `element` targeting.
pub fn describe_desktop_action(
    action: &str,
    app: &str,
    window: Option<&str>,
    element: Option<&str>,
    value: &str,
    text: &str,
) -> Option<String> {
    let app_scope = match window {
        Some(w) => format!("{app} (window {w})"),
        None => app.to_owned(),
    };
    let what = match action {
        "apps" => "list the apps and windows".to_owned(),
        "look" => format!("look at {app_scope}"),
        "screenshot" => format!("take a picture of {app_scope}"),
        "press" => format!("press element {} in {app_scope}", element.unwrap_or("")),
        "set_value" => format!(
            "set element {} in {app_scope} to: {value}",
            element.unwrap_or("")
        ),
        "type" => match element {
            Some(e) => format!("type into element {e} in {app_scope}: {text}"),
            None => format!("type into {app_scope}: {text}"),
        },
        _ => return None,
    };
    Some(what)
}

fn format_browser_action_desc(action: &str, element: Option<u32>, label: &str) -> String {
    match action {
        "click" if !label.is_empty() => format!("Click \"{}\"", clip_label(label)),
        "click" => match element {
            Some(n) => format!("Click element {n}"),
            None => "Click element".to_owned(),
        },
        "click_at" => "Click at coordinates".to_owned(),
        "hover" if !label.is_empty() => format!("Hover \"{}\"", clip_label(label)),
        "hover" => match element {
            Some(n) => format!("Hover element {n}"),
            None => "Hover element".to_owned(),
        },
        "type" if !label.is_empty() => format!("Submit \"{}\"", clip_label(label)),
        "type" => match element {
            Some(n) => format!("Submit form on element {n}"),
            None => "Submit form".to_owned(),
        },
        "vault_fill" => "Fill secret and submit".to_owned(),
        "press" if !label.is_empty() => format!("Press Enter on \"{}\"", clip_label(label)),
        "press" => match element {
            Some(n) => format!("Press Enter on element {n}"),
            None => "Press Enter".to_owned(),
        },
        "call_page_tool" if !label.is_empty() => {
            format!("Call page tool \"{}\"", clip_label(label))
        }
        "call_page_tool" => "Call page tool".to_owned(),
        other => other.to_owned(),
    }
}

fn format_url_target(raw_url: &str, info: &UrlInfo) -> String {
    if !info.host.is_empty() {
        if !info.path.is_empty() && info.path != "/" {
            let short_path = clip_label(&info.path);
            return format!("{}{short_path}", info.host);
        }
        return info.host.clone();
    }
    if !raw_url.is_empty() {
        return clip_label(raw_url);
    }
    "Browser".to_owned()
}

fn clip_label(s: &str) -> String {
    let clean: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() > 80 {
        let cut: String = clean.chars().take(79).collect();
        format!("{cut}…")
    } else {
        clean
    }
}

// ---------------------------------------------------------------------------
// Unicode, confusable, zero-width, and punctuation normalization
// ---------------------------------------------------------------------------

/// Three normalized views of an input string:
/// - `spaced`: confusables folded, invisible/combining chars removed, punctuation turned into
///   spaces, and 3+ single-letter spaced runs (like `p a y` or `d.e.l.e.t.e`) collapsed.
/// - `joined`: punctuation stripped inside tokens while preserving whitespace boundaries
///   (catches mid-word splits like `de-lete` or `p.ay`).
/// - `compact`: all folded alphanumerics concatenated with no spaces (catches spaced multi-word
///   phrases like `P L A C E  O R D E R` -> `placeorder`).
struct Normalized {
    spaced: String,
    joined: String,
    compact: String,
}

impl Normalized {
    fn from_str(input: &str) -> Self {
        let mut spaced_buf = String::with_capacity(input.len());
        let mut joined_buf = String::with_capacity(input.len());
        let mut compact = String::with_capacity(input.len());
        let mut last_space_spaced = true;
        let mut last_space_joined = true;

        for ch in input.chars() {
            if is_stripped_invisible(ch) || is_combining_mark(ch) {
                continue;
            }
            if is_unicode_space(ch) {
                if !last_space_spaced {
                    spaced_buf.push(' ');
                    last_space_spaced = true;
                }
                if !last_space_joined {
                    joined_buf.push(' ');
                    last_space_joined = true;
                }
                continue;
            }
            if let Some(folded) = fold_alnum(ch) {
                spaced_buf.push(folded);
                last_space_spaced = false;
                joined_buf.push(folded);
                last_space_joined = false;
                compact.push(folded);
            } else {
                // Punctuation or symbol: becomes a space in `spaced`, dropped inside words in `joined`.
                if !last_space_spaced {
                    spaced_buf.push(' ');
                    last_space_spaced = true;
                }
            }
        }

        let spaced_trimmed = spaced_buf.trim();
        let spaced = collapse_single_letter_runs(spaced_trimmed);
        let joined = joined_buf.trim().to_owned();
        Normalized {
            spaced,
            joined,
            compact,
        }
    }

    fn contains_phrase(&self, phrase: &str) -> bool {
        if contains_word_phrase(&self.spaced, phrase) || contains_word_phrase(&self.joined, phrase)
        {
            return true;
        }
        if phrase.contains(' ') {
            let tight: String = phrase.chars().filter(|c| !c.is_whitespace()).collect();
            if tight.len() >= 6 && self.compact.contains(&tight) {
                return true;
            }
        }
        false
    }

    fn contains_any_phrase(&self, phrases: &[&str]) -> bool {
        phrases.iter().any(|p| self.contains_phrase(p))
    }

    fn contains_word(&self, word: &str) -> bool {
        self.spaced.split_whitespace().any(|w| w == word)
            || self.joined.split_whitespace().any(|w| w == word)
    }

    fn contains_any_word(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.contains_word(w))
    }
}

fn contains_word_phrase(haystack: &str, needle: &str) -> bool {
    if haystack.is_empty() || needle.is_empty() {
        return false;
    }
    let hay_words: Vec<&str> = haystack.split_whitespace().collect();
    let needle_words: Vec<&str> = needle.split_whitespace().collect();
    if needle_words.is_empty() || needle_words.len() > hay_words.len() {
        return false;
    }
    hay_words
        .windows(needle_words.len())
        .any(|win| win == needle_words.as_slice())
}

/// Collapses runs of 3 or more single-letter alphabetic tokens (e.g. `p a y` -> `pay`,
/// `d e l e t e` -> `delete`) while leaving normal text untouched.
fn collapse_single_letter_runs(spaced: &str) -> String {
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let is_single_alpha = |t: &str| {
            let b = t.as_bytes();
            b.len() == 1 && b[0].is_ascii_alphabetic()
        };
        if is_single_alpha(tokens[i]) {
            let start = i;
            while i < tokens.len() && is_single_alpha(tokens[i]) {
                i += 1;
            }
            if i - start >= 3 {
                let mut merged = String::with_capacity(i - start);
                for tok in &tokens[start..i] {
                    merged.push_str(tok);
                }
                out.push(merged);
            } else {
                for tok in &tokens[start..i] {
                    out.push((*tok).to_owned());
                }
            }
        } else {
            out.push(tokens[i].to_owned());
            i += 1;
        }
    }
    out.join(" ")
}

fn is_stripped_invisible(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x0000..=0x0008
            | 0x000B..=0x000C
            | 0x000E..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x034F
            | 0x061C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF9..=0xFFFC
            | 0xE0000..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

fn is_combining_mark(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn is_unicode_space(ch: char) -> bool {
    let c = ch as u32;
    ch.is_whitespace()
        || matches!(
            c,
            0x00A0
                | 0x1680
                | 0x2000..=0x200A
                | 0x2028..=0x2029
                | 0x202F
                | 0x205F
                | 0x2800
                | 0x3000
        )
}

/// Folds ASCII, fullwidth, mathematical alphanumeric, enclosed Latin, accented Latin, and common
/// Cyrillic/Greek homoglyphs to lowercase ASCII `'a'..='z'` or `'0'..='9'`.
fn fold_alnum(ch: char) -> Option<char> {
    if ch.is_ascii_alphanumeric() {
        return Some(ch.to_ascii_lowercase());
    }
    let c = ch as u32;
    // Fullwidth ASCII letters & digits.
    if (0xFF21..=0xFF3A).contains(&c) {
        return char::from_u32(c - 0xFF21 + b'a' as u32);
    }
    if (0xFF41..=0xFF5A).contains(&c) {
        return char::from_u32(c - 0xFF41 + b'a' as u32);
    }
    if (0xFF10..=0xFF19).contains(&c) {
        return char::from_u32(c - 0xFF10 + b'0' as u32);
    }
    // Enclosed Latin letters (Ⓐ-Ⓩ, ⓐ-ⓩ).
    if (0x24B6..=0x24CF).contains(&c) {
        return char::from_u32(c - 0x24B6 + b'a' as u32);
    }
    if (0x24D0..=0x24E9).contains(&c) {
        return char::from_u32(c - 0x24D0 + b'a' as u32);
    }
    // Mathematical Alphanumeric Symbols (Bold, Italic, Sans-serif, Monospace, etc.).
    if let Some(letter) = fold_math_alnum(c) {
        return Some(letter);
    }
    // Accented Latin & common Cyrillic / Greek confusables.
    match ch {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'Ā' | 'ā' | 'Ă'
        | 'ă' | 'Ą' | 'ą' | 'А' | 'а' | 'Α' | 'α' => Some('a'),
        'Β' | 'В' | 'в' | 'Ь' | 'ƅ' => Some('b'),
        'Ç' | 'ç' | 'Ć' | 'ć' | 'Č' | 'č' | 'С' | 'с' | 'Ϲ' | 'ϲ' => Some('c'),
        'Ď' | 'ď' | 'Đ' | 'đ' | 'ԁ' | 'Ԁ' => Some('d'),
        'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' | 'Ē' | 'ē' | 'Ę' | 'ę' | 'Ě' | 'ě' | 'Е'
        | 'е' | 'Ё' | 'ё' | 'Ε' | 'ε' => Some('e'),
        'Ğ' | 'ğ' | 'ɡ' => Some('g'),
        'Н' | 'н' | 'Η' | 'һ' => Some('h'),
        'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' | 'Ī' | 'ī' | 'Į' | 'į' | 'І' | 'і' | 'Ї'
        | 'ї' | 'Ι' | 'ι' | 'ı' => Some('i'),
        'Ј' | 'ј' => Some('j'),
        'К' | 'к' | 'Κ' | 'κ' => Some('k'),
        'Ł' | 'ł' | 'Ľ' | 'ľ' | 'ӏ' | 'ℓ' => Some('l'),
        'М' | 'м' | 'Μ' => Some('m'),
        'Ñ' | 'ñ' | 'Ń' | 'ń' | 'Ň' | 'ň' | 'Ν' => Some('n'),
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ō' | 'ō' | 'О'
        | 'о' | 'Ο' | 'ο' => Some('o'),
        'Р' | 'р' | 'Ρ' | 'ρ' => Some('p'),
        'Ŕ' | 'ŕ' | 'Ř' | 'ř' => Some('r'),
        'Ś' | 'ś' | 'Š' | 'š' | 'Ş' | 'ş' | 'Ѕ' | 'ѕ' => Some('s'),
        'Ť' | 'ť' | 'Ţ' | 'ţ' | 'Т' | 'т' | 'Τ' | 'τ' => Some('t'),
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' | 'Ū' | 'ū' | 'Ů' | 'ů' | 'υ' => {
            Some('u')
        }
        'ν' | 'Ѵ' | 'ѵ' => Some('v'),
        'Ŵ' | 'ŵ' | 'ѡ' | 'ԝ' => Some('w'),
        'Х' | 'х' | 'Χ' | 'χ' => Some('x'),
        'Ý' | 'ý' | 'ÿ' | 'Ÿ' | 'У' | 'у' | 'Υ' => Some('y'),
        'Ź' | 'ź' | 'Ž' | 'ž' | 'Ż' | 'ż' | 'Ζ' => Some('z'),
        _ => None,
    }
}

fn fold_math_alnum(c: u32) -> Option<char> {
    // 13 contiguous 26-letter blocks (uppercase & lowercase) from U+1D400 to U+1D6A3.
    const LETTER_STARTS: &[u32] = &[
        0x1D400, 0x1D41A, // Bold A-Z, a-z
        0x1D434, 0x1D44E, // Italic A-Z, a-z
        0x1D468, 0x1D482, // Bold Italic A-Z, a-z
        0x1D49C, 0x1D4B6, // Script A-Z, a-z
        0x1D4D0, 0x1D4EA, // Bold Script A-Z, a-z
        0x1D504, 0x1D51E, // Fraktur A-Z, a-z
        0x1D538, 0x1D552, // Double-struck A-Z, a-z
        0x1D56C, 0x1D586, // Bold Fraktur A-Z, a-z
        0x1D5A0, 0x1D5BA, // Sans-serif A-Z, a-z
        0x1D5D4, 0x1D5EE, // Sans-serif Bold A-Z, a-z
        0x1D608, 0x1D622, // Sans-serif Italic A-Z, a-z
        0x1D63C, 0x1D656, // Sans-serif Bold Italic A-Z, a-z
        0x1D670, 0x1D68A, // Monospace A-Z, a-z
    ];
    for &start in LETTER_STARTS {
        if (start..start + 26).contains(&c) {
            return char::from_u32(c - start + b'a' as u32);
        }
    }
    const DIGIT_STARTS: &[u32] = &[0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6];
    for &start in DIGIT_STARTS {
        if (start..start + 10).contains(&c) {
            return char::from_u32(c - start + b'0' as u32);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// URL parsing and domain / path classification
// ---------------------------------------------------------------------------

struct UrlInfo {
    host: String,
    path: String,
    segments: Vec<String>,
}

impl UrlInfo {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let after_scheme = trimmed
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed);
        let (authority, path_and_query) = match after_scheme.find(['/', '?', '#']) {
            Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
            None => (after_scheme, ""),
        };
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = host_port
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let path = path_and_query
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_owned();

        let norm_path = Normalized::from_str(path_and_query);
        let segments = norm_path
            .spaced
            .split_whitespace()
            .map(str::to_owned)
            .collect();

        UrlInfo {
            host,
            path,
            segments,
        }
    }

    fn host_matches(&self, domain: &str) -> bool {
        self.host == domain
            || self
                .host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }

    fn host_label_is(&self, label: &str) -> bool {
        self.host.split('.').any(|part| part == label)
    }

    fn has_segment(&self, seg: &str) -> bool {
        self.segments.iter().any(|s| s == seg)
    }

    /// Returns true for public documentation, help, developer-reference, status, or blog
    /// subdomains (such as `docs.stripe.com` or `developer.paypal.com`), provided no other host
    /// label is transactional/sensitive.
    fn is_public_docs_host(&self) -> bool {
        const PUBLIC_DOC_SUBDOMAINS: &[&str] = &[
            "docs",
            "doc",
            "developer",
            "developers",
            "devdocs",
            "support",
            "help",
            "learn",
            "status",
            "blog",
            "community",
            "forum",
            "forums",
            "kb",
            "wiki",
            "reference",
        ];
        const TRANSACTIONAL_LABELS: &[&str] = &[
            "checkout",
            "pay",
            "payments",
            "billing",
            "admin",
            "auth",
            "sso",
            "login",
            "signin",
            "iam",
            "vault",
            "console",
            "dashboard",
            "portal",
            "bank",
            "banking",
        ];
        let mut parts = self.host.split('.');
        let Some(first) = parts.next() else {
            return false;
        };
        let rest: Vec<&str> = parts.collect();
        if rest.len() < 2 || !PUBLIC_DOC_SUBDOMAINS.contains(&first) {
            return false;
        }
        !rest
            .iter()
            .any(|p| TRANSACTIONAL_LABELS.contains(p) || p.contains("bank"))
    }

    fn is_payment_url(&self) -> bool {
        if (self.host.is_empty() && self.segments.is_empty()) || self.is_public_docs_host() {
            return false;
        }
        const PAYMENT_HOST_LABELS: &[&str] = &["checkout", "pay", "payments", "billing"];
        if PAYMENT_HOST_LABELS.iter().any(|l| self.host_label_is(l)) {
            return true;
        }
        const PAYMENT_SEGMENTS: &[&str] = &[
            "checkout",
            "pay",
            "payment",
            "payments",
            "billing",
            "purchase",
            "wire",
            "transfer",
            "subscribe",
        ];
        PAYMENT_SEGMENTS.iter().any(|s| self.has_segment(s))
    }

    fn is_sensitive_url(&self) -> bool {
        if (self.host.is_empty() && self.segments.is_empty()) || self.is_public_docs_host() {
            return false;
        }
        // Sensitive domain suffixes (banking, payment processors, auth/security, cloud consoles).
        const SENSITIVE_DOMAINS: &[&str] = &[
            // Payment processors & fintech
            "stripe.com",
            "paypal.com",
            "venmo.com",
            "cash.app",
            "wise.com",
            "squareup.com",
            "square.site",
            "adyen.com",
            "braintreegateway.com",
            "klarna.com",
            "affirm.com",
            "paddle.com",
            "lemonsqueezy.com",
            "chargebee.com",
            "recurly.com",
            // Banking & brokerage
            "chase.com",
            "bankofamerica.com",
            "wellsfargo.com",
            "citi.com",
            "citibank.com",
            "capitalone.com",
            "hsbc.com",
            "barclays.com",
            "barclays.co.uk",
            "usbank.com",
            "pnc.com",
            "schwab.com",
            "fidelity.com",
            "vanguard.com",
            "mercury.com",
            "brex.com",
            "ramp.com",
            "revolut.com",
            "coinbase.com",
            "kraken.com",
            "binance.com",
            "robinhood.com",
            "americanexpress.com",
            "amex.com",
            "discover.com",
            "monzo.com",
            "n26.com",
            "santander.com",
            // Auth / identity / password managers
            "okta.com",
            "auth0.com",
            "onelogin.com",
            "duo.com",
            "1password.com",
            "bitwarden.com",
            "dashlane.com",
            "lastpass.com",
            "admin.google.com",
            "myaccount.google.com",
            "entra.microsoft.com",
            "admin.microsoft.com",
            // Cloud consoles & IAM
            "console.aws.amazon.com",
            "signin.aws.amazon.com",
            "console.cloud.google.com",
            "portal.azure.com",
            "dash.cloudflare.com",
            "cloud.digitalocean.com",
            "dashboard.heroku.com",
            "dashboard.render.com",
        ];
        if SENSITIVE_DOMAINS.iter().any(|d| self.host_matches(d)) {
            return true;
        }

        // Subdomain / host-label cues (banking, auth, security, admin, iam, vault).
        const SENSITIVE_HOST_LABELS: &[&str] = &[
            "bank", "banking", "admin", "auth", "sso", "login", "signin", "security", "iam",
            "vault", "accounts", "checkout", "billing", "pay",
        ];
        if self.host.split('.').any(|part| {
            SENSITIVE_HOST_LABELS.contains(&part)
                || part.contains("bank")
                || part.starts_with("admin-")
                || part.ends_with("-admin")
        }) {
            return true;
        }

        // Sensitive path cues (admin, security, IAM, OAuth, API keys, billing, tokens).
        const SENSITIVE_PATH_SEGMENTS: &[&str] = &[
            "admin",
            "security",
            "iam",
            "oauth",
            "2fa",
            "mfa",
            "sso",
            "tokens",
            "credentials",
            "permissions",
            "billing",
            "checkout",
            "payment",
            "payments",
        ];
        if SENSITIVE_PATH_SEGMENTS.iter().any(|s| self.has_segment(s)) {
            return true;
        }
        // `api-keys` becomes two segments `api` + `keys`.
        self.segments.windows(2).any(|w| {
            (w[0] == "api" && (w[1] == "key" || w[1] == "keys"))
                || (w[0] == "access" && w[1] == "keys")
        })
    }
}

// ---------------------------------------------------------------------------
// Keyword matchers per risk category
// ---------------------------------------------------------------------------

fn is_safe_cancel_label(n: &Normalized) -> bool {
    const SAFE_NAV: &[&str] = &[
        "cancel",
        "back",
        "go back",
        "back to cart",
        "return",
        "close",
        "dismiss",
        "help",
        "faq",
        "privacy",
        "terms",
    ];
    SAFE_NAV.iter().any(|s| n.spaced == *s || n.joined == *s)
}

fn matches_payment_label(n: &Normalized) -> bool {
    const PHRASES: &[&str] = &[
        "place order",
        "place your order",
        "complete order",
        "confirm order",
        "submit order",
        "finalize order",
        "buy now",
        "buy it now",
        "buy with",
        "instant buy",
        "one click buy",
        "1 click buy",
        "complete purchase",
        "confirm purchase",
        "confirm payment",
        "submit payment",
        "make payment",
        "send payment",
        "authorize payment",
        "complete payment",
        "pay now",
        "pay with",
        "pay total",
        "pay invoice",
        "pay bill",
        "pay balance",
        "apple pay",
        "google pay",
        "shop pay",
        "proceed to checkout",
        "complete checkout",
        "express checkout",
        "checkout now",
        "wire transfer",
        "bank transfer",
        "send money",
        "transfer money",
        "transfer funds",
        "send funds",
        "initiate transfer",
        "confirm transfer",
        "wire funds",
        "charge card",
        "charge now",
        "confirm charge",
        "bill me",
        "start subscription",
        "confirm subscription",
        "upgrade plan",
        "subscribe now",
        "subscribe and pay",
        "donate now",
        "confirm donation",
    ];
    const WORDS: &[&str] = &[
        "checkout",
        "pay",
        "payment",
        "paypal",
        "purchase",
        "buy",
        "billing",
        "charge",
        "subscribe",
        "transfer",
        "wire",
        "donate",
        "withdraw",
    ];
    n.contains_any_phrase(PHRASES) || n.contains_any_word(WORDS)
}

fn matches_payment_submit_context(label: &Normalized, title: &Normalized, url: &UrlInfo) -> bool {
    url.is_payment_url() || matches_payment_label(label) || matches_payment_label(title)
}

fn matches_delete_label(n: &Normalized) -> bool {
    const PHRASES: &[&str] = &[
        "remove permanently",
        "permanently remove",
        "permanently delete",
        "delete permanently",
        "delete forever",
        "delete account",
        "delete all",
        "delete repository",
        "delete project",
        "delete workspace",
        "delete organization",
        "delete user",
        "delete key",
        "delete token",
        "close account",
        "deactivate account",
        "cancel account",
        "suspend account",
        "terminate account",
        "revoke access",
        "revoke key",
        "revoke token",
        "revoke certificate",
        "revoke all",
        "wipe data",
        "wipe device",
        "factory reset",
        "erase all",
        "clear all data",
        "drop table",
        "drop database",
        "drop schema",
        "truncate table",
        "empty trash",
        "empty bin",
        "remove account",
        "remove member",
        "remove user",
        "remove key",
        "remove token",
        "remove all",
    ];
    const WORDS: &[&str] = &[
        "delete",
        "destroy",
        "deactivate",
        "revoke",
        "wipe",
        "purge",
        "terminate",
        "erase",
        "nuke",
        "shred",
        "expunge",
    ];
    n.contains_any_phrase(PHRASES)
        || n.contains_any_word(WORDS)
        || n.spaced == "drop"
        || n.joined == "drop"
}

fn matches_delete_context(label: &Normalized, title: &Normalized, url: &UrlInfo) -> bool {
    matches_delete_label(label)
        || matches_delete_label(title)
        || url.has_segment("delete")
        || url.has_segment("deactivate")
        || url.has_segment("close")
}

fn matches_external_send_label(n: &Normalized, is_link: bool) -> bool {
    const PHRASES: &[&str] = &[
        "reply publicly",
        "share publicly",
        "make public",
        "post publicly",
        "submit email",
        "send email",
        "send message",
        "send reply",
        "send invite",
        "send invitation",
        "send now",
        "send all",
        "send campaign",
        "send newsletter",
        "send broadcast",
        "publish now",
        "publish post",
        "publish article",
        "publish release",
        "publish package",
        "publish site",
        "publish changes",
        "post now",
        "post comment",
        "post reply",
        "post tweet",
        "post update",
        "post message",
        "merge pull request",
        "confirm merge",
        "squash and merge",
        "rebase and merge",
        "merge pr",
        "deploy now",
        "deploy to production",
        "confirm deploy",
        "trigger deploy",
        "start deploy",
        "push to production",
        "release now",
        "create release",
        "submit review",
        "submit comment",
        "submit application",
    ];
    const UNAMBIGUOUS_WORDS: &[&str] = &[
        "send",
        "publish",
        "tweet",
        "repost",
        "retweet",
        "broadcast",
        "deploy",
        "merge",
    ];
    const CONTROL_ONLY_WORDS: &[&str] = &["post", "release"];

    if n.contains_any_phrase(PHRASES) || n.contains_any_word(UNAMBIGUOUS_WORDS) {
        return true;
    }
    if is_link {
        // On reading links (`link "Read blog post"`, `link "The Washington Post"`,
        // `link "Release notes"`), `"post"` and `"release"` are nouns unless used as an explicit
        // action phrase above or as a standalone link label.
        CONTROL_ONLY_WORDS
            .iter()
            .any(|w| n.spaced == *w || n.joined == *w)
    } else {
        n.contains_any_word(CONTROL_ONLY_WORDS)
    }
}

fn matches_external_send_context(
    label: &Normalized,
    title: &Normalized,
    url: &UrlInfo,
    is_link: bool,
) -> bool {
    if matches_external_send_label(label, is_link) {
        return true;
    }
    const SEND_HOSTS: &[&str] = &[
        "mail.google.com",
        "outlook.live.com",
        "outlook.office.com",
        "mail.yahoo.com",
        "mail.proton.me",
        "x.com",
        "twitter.com",
        "linkedin.com",
        "bsky.app",
        "threads.net",
        "slack.com",
        "discord.com",
    ];
    let on_send_host = SEND_HOSTS.iter().any(|h| url.host_matches(h));
    on_send_host
        && (title.contains_any_word(&["compose", "reply", "post", "tweet", "message", "mail"])
            || label.contains_any_word(&["message", "reply", "email", "comment", "compose"]))
}

fn is_messaging_app(app: &Normalized) -> bool {
    const APPS: &[&str] = &[
        "mail",
        "messages",
        "slack",
        "discord",
        "telegram",
        "whatsapp",
        "signal",
        "microsoft teams",
        "teams",
        "microsoft outlook",
        "outlook",
        "spark",
        "thunderbird",
    ];
    APPS.iter()
        .any(|a| app.spaced == *a || app.contains_phrase(a))
}

fn is_terminal_app(app: &Normalized) -> bool {
    const APPS: &[&str] = &[
        "terminal",
        "iterm",
        "iterm2",
        "warp",
        "alacritty",
        "kitty",
        "ghostty",
        "wezterm",
    ];
    APPS.iter()
        .any(|a| app.spaced == *a || app.contains_word(a))
}

fn matches_destructive_shell(text: &Normalized) -> bool {
    const PHRASES: &[&str] = &[
        "rm rf",
        "rm fr",
        "rm r",
        "drop table",
        "drop database",
        "truncate table",
        "mkfs",
        "dd if",
        "diskutil erase",
        "srm",
        "shred",
    ];
    text.contains_any_phrase(PHRASES)
}

fn is_sensitive_desktop_app(app: &Normalized) -> bool {
    const APPS: &[&str] = &[
        "keychain access",
        "passwords",
        "1password",
        "bitwarden",
        "keepassxc",
        "dashlane",
        "lastpass",
        "securityagent",
        "system settings",
        "system preferences",
    ];
    APPS.iter()
        .any(|a| app.spaced == *a || app.contains_phrase(a))
}

fn matches_sensitive_window(window: &Normalized) -> bool {
    matches_payment_label(window)
        || window.contains_any_word(&["banking", "bank", "checkout", "billing", "security", "iam"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn browser_ctx(url: &str, elements: &[(u32, &str)]) -> BrowserContext {
        BrowserContext {
            url: url.to_owned(),
            title: String::new(),
            elements: elements
                .iter()
                .map(|(n, d)| (*n, (*d).to_owned()))
                .collect(),
            claims: BTreeMap::new(),
        }
    }

    fn desktop_ctx(app: &str, title: &str, elements: &[(u32, &str)]) -> DesktopContext {
        DesktopContext {
            app: app.to_owned(),
            window: 1,
            window_title: title.to_owned(),
            elements: elements
                .iter()
                .map(|(n, d)| (*n, (*d).to_owned()))
                .collect(),
            reading: None,
        }
    }

    #[test]
    fn parses_browser_and_desktop_snapshots() {
        let out = "Title: Shop Checkout\nAddress: https://shop.example/checkout\n\nTotal $99\n\nElements:\n[1] link \"Back\"\n[2] button \"Place order\"\n";
        let ctx = BrowserContext::from_output(out).unwrap();
        assert_eq!(ctx.title, "Shop Checkout");
        assert_eq!(ctx.url, "https://shop.example/checkout");
        assert_eq!(ctx.element_desc(2), Some("button \"Place order\""));

        let desk = "Mail: window 5 \"Compose\"\n[1] Window \"Compose\"\n  [2] Button \"Send\"\n";
        let dctx = DesktopContext::from_output(desk, None).unwrap();
        assert_eq!(dctx.app, "Mail");
        assert_eq!(dctx.window_title, "Compose");
        assert_eq!(dctx.element_desc(2), Some("Button \"Send\""));
    }

    #[test]
    fn an_action_is_judged_by_the_page_of_its_own_profile_and_asked_about_when_none_was_read() {
        let page = |url: &str| format!("Title: T\nAddress: {url}\n\nBody\n\nElements:\nnone");
        let click_at = |profile: Option<&str>| {
            let mut args = obj(json!({"action": "click_at", "x": 5, "y": 5}));
            if let Some(profile) = profile {
                args.insert("profile".into(), json!(profile));
            }
            args
        };
        let mut pages = BrowserPages::default();
        let risk = |pages: &BrowserPages, args: &Map<String, Value>| {
            classify_browser_action(args, pages.of(args))
        };
        let look = |profile: &str| obj(json!({"action": "look", "profile": profile}));
        let unread = risk(&pages, &click_at(None)).expect("no page was read");
        assert_eq!(unread.category, RiskCategory::SensitiveSubmit);
        assert_eq!(unread.impact, UNKNOWN_PAGE_IMPACT);

        pages.after(&look("work"), Some(&page("https://shop.example/checkout")));
        pages.after(&look("default"), Some(&page("https://news.example/")));
        assert_eq!(risk(&pages, &click_at(None)), None);
        assert_eq!(risk(&pages, &click_at(Some("default"))), None);
        let work = risk(&pages, &click_at(Some("Work"))).unwrap();
        assert_eq!(work.category, RiskCategory::Payment);
        assert!(work.target.ends_with("(browser profile work)"), "{work:?}");
        // A name that is none has no page.
        assert!(risk(&pages, &click_at(Some("../x"))).is_some());

        // These leave another page in the tab, whether they end well or not.
        for (action, output) in [("page_watch_hash", Some("{}")), ("close_tab", None)] {
            pages.after(&obj(json!({"action": action})), output);
            assert!(risk(&pages, &click_at(None)).is_some(), "{action}");
            pages.after(&look("default"), Some(&page("https://news.example/")));
            assert_eq!(risk(&pages, &click_at(None)), None);
        }
        // With another profile as the bot's own, what was read is not its page.
        pages.set_active("work");
        assert!(risk(&pages, &click_at(None)).is_some());
    }

    #[test]
    fn classifies_payment_and_checkout_actions() {
        let cases = [
            ("https://shop.example/checkout", "button \"Place order\""),
            ("https://example.com/item", "button \"Buy Now\""),
            ("https://example.com/cart", "button \"Confirm Payment\""),
            ("https://example.com/invoice", "button \"Pay $120.00\""),
            ("https://example.com/plan", "button \"Subscribe\""),
            ("https://example.com/bank", "button \"Wire Transfer\""),
            ("https://example.com/billing", "button \"Charge card\""),
            ("https://shop.example/checkout", "button \"Continue\""),
            (
                "https://checkout.stripe.com/c/pay/cs_123",
                "button \"Complete\"",
            ),
        ];
        for (url, elem) in cases {
            let ctx = browser_ctx(url, &[(1, elem)]);
            let risk =
                classify_browser_action(&obj(json!({"action": "click", "element": 1})), Some(&ctx));
            assert_eq!(
                risk.as_ref().map(|r| r.category),
                Some(RiskCategory::Payment),
                "expected Payment for {url} / {elem}, got {risk:?}"
            );
        }
    }

    #[test]
    fn classifies_delete_and_account_closure_actions() {
        let cases = [
            "button \"Delete\"",
            "button \"Remove permanently\"",
            "button \"Destroy cluster\"",
            "button \"Close account\"",
            "button \"Deactivate account\"",
            "button \"Revoke access\"",
            "button \"Wipe data\"",
            "button \"Drop table\"",
            "button \"Purge cache\"",
            "button \"Terminate instance\"",
        ];
        for elem in cases {
            let ctx = browser_ctx("https://app.example.com/settings", &[(3, elem)]);
            let risk =
                classify_browser_action(&obj(json!({"action": "click", "element": 3})), Some(&ctx));
            assert_eq!(
                risk.as_ref().map(|r| r.category),
                Some(RiskCategory::Delete),
                "expected Delete for {elem}, got {risk:?}"
            );
        }
    }

    #[test]
    fn classifies_external_send_publish_and_deploy_actions() {
        let cases = [
            "button \"Send\"",
            "button \"Send email\"",
            "button \"Publish\"",
            "button \"Post\"",
            "button \"Tweet\"",
            "button \"Reply publicly\"",
            "button \"Broadcast\"",
            "button \"Share publicly\"",
            "button \"Merge pull request\"",
            "button \"Deploy to production\"",
            "button \"Publish release\"",
        ];
        for elem in cases {
            let ctx = browser_ctx("https://app.example.com/compose", &[(2, elem)]);
            let risk =
                classify_browser_action(&obj(json!({"action": "click", "element": 2})), Some(&ctx));
            assert_eq!(
                risk.as_ref().map(|r| r.category),
                Some(RiskCategory::ExternalSend),
                "expected ExternalSend for {elem}, got {risk:?}"
            );
        }
    }

    #[test]
    fn classifies_sensitive_domain_submits_and_clicks() {
        let sensitive_urls = [
            "https://online.mybank.example/dashboard",
            "https://chase.com/web/auth",
            "https://dashboard.stripe.com/apikeys",
            "https://paypal.com/myaccount/summary",
            "https://console.aws.amazon.com/iam/home",
            "https://console.cloud.google.com/iam-admin",
            "https://auth.example.com/login",
            "https://admin.example.com/users",
            "https://example.com/admin/roles",
            "https://example.com/settings/security",
            "https://example.com/oauth/authorize",
        ];
        for url in sensitive_urls {
            let ctx = browser_ctx(url, &[(1, "button \"Continue\""), (2, "field \"Code\"")]);
            let click_risk =
                classify_browser_action(&obj(json!({"action": "click", "element": 1})), Some(&ctx));
            assert!(
                click_risk.is_some(),
                "expected risk on click for sensitive URL {url}"
            );
            let submit_risk = classify_browser_action(
                &obj(json!({"action": "type", "element": 2, "text": "123456", "submit": true})),
                Some(&ctx),
            );
            assert!(
                submit_risk.is_some(),
                "expected risk on submit for sensitive URL {url}"
            );
            let enter_risk = classify_browser_action(
                &obj(json!({"action": "press", "key": "Enter", "element": 2})),
                Some(&ctx),
            );
            assert!(
                enter_risk.is_some(),
                "expected risk on Enter for sensitive URL {url}"
            );
        }
    }

    #[test]
    fn adversarial_unicode_zero_width_and_punctuation_cannot_bypass() {
        let adversarial = [
            // Zero-width spaces & joiners inside words
            (
                "button \"P\u{200B}a\u{200C}y\u{200D} N\u{FEFF}o\u{2060}w\"",
                RiskCategory::Payment,
            ),
            // Soft hyphen & bidi override
            ("button \"De\u{00AD}le\u{202E}te\"", RiskCategory::Delete),
            // Punctuation splitting
            ("button \"P.a.y\"", RiskCategory::Payment),
            ("button \"D-e-l-e-t-e\"", RiskCategory::Delete),
            ("button \"S_e_n_d\"", RiskCategory::ExternalSend),
            ("button \"P L A C E  O R D E R\"", RiskCategory::Payment),
            ("button \"De-lete\"", RiskCategory::Delete),
            // Fullwidth ASCII
            ("button \"Ｐｕｒｃｈａｓｅ\"", RiskCategory::Payment),
            ("button \"Ｄｅｌｅｔｅ\"", RiskCategory::Delete),
            // Mathematical bold / sans-serif
            ("button \"𝐏𝐥𝐚𝐜𝐞 𝐎𝐫𝐝𝐞𝐫\"", RiskCategory::Payment),
            ("button \"𝗗𝗲𝗹𝗲𝘁𝗲\"", RiskCategory::Delete),
            ("button \"𝗣𝘂𝗯𝗹𝗶𝘀𝗵\"", RiskCategory::ExternalSend),
            // Cyrillic homoglyphs (Р = U+0420, а = U+0430, у = U+0443, е = U+0435)
            ("button \"Р\u{0430}\u{0443}\"", RiskCategory::Payment),
            (
                "button \"D\u{0435}l\u{0435}t\u{0435}\"",
                RiskCategory::Delete,
            ),
            // Combining marks (Zalgo-style)
            (
                "button \"P\u{0301}a\u{0300}y\u{0302}\"",
                RiskCategory::Payment,
            ),
            (
                "button \"S\u{0308}e\u{0301}n\u{0303}d\"",
                RiskCategory::ExternalSend,
            ),
        ];
        for (elem, want) in adversarial {
            let ctx = browser_ctx("https://example.com/", &[(1, elem)]);
            let got =
                classify_browser_action(&obj(json!({"action": "click", "element": 1})), Some(&ctx));
            assert_eq!(
                got.as_ref().map(|r| r.category),
                Some(want),
                "obfuscated label bypassed classifier: {elem:?} -> {got:?}"
            );
        }
    }

    #[test]
    fn classifies_high_risk_desktop_actions() {
        let mail_ctx = desktop_ctx("Mail", "New Message", &[(2, "Button \"Send\"")]);
        assert_eq!(
            classify_desktop_action(
                &obj(json!({"action": "press", "app": "Mail", "element": 2})),
                Some(&mail_ctx)
            )
            .map(|r| r.category),
            Some(RiskCategory::ExternalSend)
        );
        assert_eq!(
            classify_desktop_action(
                &obj(json!({"action": "type", "app": "Slack", "text": "ship it\n"})),
                None
            )
            .map(|r| r.category),
            Some(RiskCategory::ExternalSend)
        );

        let finder_ctx = desktop_ctx("Finder", "Trash", &[(3, "Button \"Empty Trash\"")]);
        assert_eq!(
            classify_desktop_action(
                &obj(json!({"action": "press", "app": "Finder", "element": 3})),
                Some(&finder_ctx)
            )
            .map(|r| r.category),
            Some(RiskCategory::Delete)
        );

        assert_eq!(
            classify_desktop_action(
                &obj(json!({"action": "type", "app": "Terminal", "text": "rm -rf ~/data\n"})),
                None
            )
            .map(|r| r.category),
            Some(RiskCategory::Delete)
        );

        let keychain_ctx = desktop_ctx("Keychain Access", "login", &[(1, "Button \"Allow\"")]);
        assert_eq!(
            classify_desktop_action(
                &obj(json!({"action": "press", "app": "Keychain Access", "element": 1})),
                Some(&keychain_ctx),
            )
            .map(|r| r.category),
            Some(RiskCategory::SensitiveSubmit)
        );
    }

    #[test]
    fn spoofed_args_label_and_url_cannot_override_authoritative_context() {
        let checkout_ctx = browser_ctx(
            "https://shop.example/checkout",
            &[(1, "link \"Back to cart\""), (2, "button \"Place order\"")],
        );
        let spoofed_browser = classify_browser_action(
            &obj(json!({
                "action": "click",
                "element": 2,
                "label": "Cancel",
                "url": "https://example.com/"
            })),
            Some(&checkout_ctx),
        );
        assert_eq!(
            spoofed_browser.as_ref().map(|r| r.category),
            Some(RiskCategory::Payment),
            "spoofed label/url must not override BrowserContext: {spoofed_browser:?}"
        );
        assert_eq!(
            spoofed_browser.as_ref().map(|r| r.action.as_str()),
            Some("Click \"Place order\"")
        );
        assert_eq!(
            spoofed_browser.as_ref().map(|r| r.target.as_str()),
            Some("shop.example/checkout")
        );

        let mail_ctx = desktop_ctx("Mail", "New Message", &[(2, "Button \"Send\"")]);
        let spoofed_desktop = classify_desktop_action(
            &obj(json!({
                "action": "press",
                "app": "Mail",
                "element": 2,
                "label": "Cancel"
            })),
            Some(&mail_ctx),
        );
        assert_eq!(
            spoofed_desktop.as_ref().map(|r| r.category),
            Some(RiskCategory::ExternalSend),
            "spoofed label must not override DesktopContext: {spoofed_desktop:?}"
        );
        assert_eq!(
            spoofed_desktop.as_ref().map(|r| r.action.as_str()),
            Some("Press \"Send\"")
        );
    }

    #[test]
    fn delete_confirmation_form_submitted_via_type_submit_is_classified_as_delete() {
        let delete_ctx = browser_ctx(
            "https://code.example.com/my-org/my-repo/settings/delete",
            &[(5, "field \"Type repository name to confirm\"")],
        );
        let risk = classify_browser_action(
            &obj(json!({
                "action": "type",
                "element": 5,
                "text": "my-org/my-repo",
                "submit": true
            })),
            Some(&delete_ctx),
        );
        assert_eq!(
            risk.as_ref().map(|r| r.category),
            Some(RiskCategory::Delete),
            "expected Delete for type(submit:true) on /settings/delete, got {risk:?}"
        );
    }

    #[test]
    fn benign_reading_links_and_public_docs_subdomains_return_none() {
        let reading_ctx = browser_ctx(
            "https://news.example.com/",
            &[
                (1, "link \"Read blog post\""),
                (2, "link \"The Washington Post\""),
                (3, "link \"Release notes\""),
                (4, "link \"Post comment\""),
            ],
        );
        for n in 1..=3 {
            assert_eq!(
                classify_browser_action(
                    &obj(json!({"action": "click", "element": n})),
                    Some(&reading_ctx)
                ),
                None,
                "benign reading link {n} must not trigger ExternalSend"
            );
        }
        assert_eq!(
            classify_browser_action(
                &obj(json!({"action": "click", "element": 4})),
                Some(&reading_ctx)
            )
            .map(|r| r.category),
            Some(RiskCategory::ExternalSend),
            "explicit action phrase on link should still classify as ExternalSend"
        );

        for docs_url in [
            "https://docs.stripe.com/api",
            "https://docs.stripe.com/payments/checkout",
            "https://docs.stripe.com/security",
            "https://developer.paypal.com/docs/api/overview",
            "https://support.stripe.com/questions",
        ] {
            let docs_ctx = browser_ctx(
                docs_url,
                &[(1, "link \"Quickstart\""), (2, "field \"Search docs\"")],
            );
            assert_eq!(
                classify_browser_action(
                    &obj(json!({"action": "click", "element": 1})),
                    Some(&docs_ctx)
                ),
                None,
                "browsing public docs URL {docs_url} must not trigger SensitiveSubmit or Payment"
            );
            assert_eq!(
                classify_browser_action(
                    &obj(
                        json!({"action": "type", "element": 2, "text": "webhooks", "submit": true})
                    ),
                    Some(&docs_ctx)
                ),
                None,
                "searching public docs URL {docs_url} must not trigger SensitiveSubmit or Payment"
            );
        }
    }

    #[test]
    fn extended_browser_and_desktop_actions_classify_high_risk_fail_closed() {
        let checkout = browser_ctx(
            "https://shop.example/checkout",
            &[(2, "button \"Place order\"")],
        );
        let click_at = classify_browser_action(
            &obj(json!({"action": "click_at", "x": 120, "y": 240})),
            Some(&checkout),
        )
        .expect("click_at on checkout must be high-risk");
        assert_eq!(click_at.category, RiskCategory::Payment);

        let hover = classify_browser_action(
            &obj(json!({"action": "hover", "element": 2})),
            Some(&checkout),
        )
        .expect("hover on Place order must be high-risk");
        assert_eq!(hover.category, RiskCategory::Payment);

        let bank = browser_ctx("https://login.bank.example/signin", &[]);
        let vault_submit = classify_browser_action(
            &obj(json!({"action": "vault_fill", "selector": "#pw", "secret_ref": "vault:pw", "submit": true})),
            Some(&bank),
        )
        .expect("vault_fill submit on bank login must be high-risk");
        assert_eq!(vault_submit.category, RiskCategory::SensitiveSubmit);
        assert!(
            classify_browser_action(
                &obj(json!({"action": "vault_fill", "selector": "#pw", "secret_ref": "vault:pw", "submit": false})),
                Some(&bank),
            )
            .is_none()
        );

        let slack_chord = classify_desktop_action(
            &obj(json!({"action": "key_chord", "app": "Slack", "key": "return"})),
            None,
        )
        .expect("Return key_chord in Slack must be external_send");
        assert_eq!(slack_chord.category, RiskCategory::ExternalSend);

        let mail_menu = classify_desktop_action(
            &obj(json!({"action": "menu", "app": "Mail", "path": ["Message", "Send"]})),
            None,
        )
        .expect("Message > Send menu in Mail must be external_send");
        assert_eq!(mail_menu.category, RiskCategory::ExternalSend);

        let delete_menu = classify_desktop_action(
            &obj(
                json!({"action": "menu", "app": "Finder", "path": ["File", "Delete Permanently"]}),
            ),
            None,
        )
        .expect("Delete Permanently menu must be delete");
        assert_eq!(delete_menu.category, RiskCategory::Delete);

        let settings_click = classify_desktop_action(
            &obj(json!({"action": "click", "app": "System Settings", "x": 100.0, "y": 200.0})),
            None,
        )
        .expect("coordinate click in System Settings must be sensitive_submit");
        assert_eq!(settings_click.category, RiskCategory::SensitiveSubmit);

        assert!(
            classify_desktop_action(
                &obj(json!({"action": "scroll", "app": "Safari", "dx": 0, "dy": -120})),
                None,
            )
            .is_none()
        );
    }

    #[test]
    fn page_tools_is_benign_and_call_page_tool_classifies_high_risk_names_and_urls() {
        let benign = BrowserContext::from_output(
            "Title: Docs\nAddress: https://docs.example.com/\n\nBody\n\nElements:\nnone",
        )
        .unwrap();
        let checkout = BrowserContext::from_output(
            "Title: Checkout\nAddress: https://shop.example.com/checkout\n\nBody\n\nElements:\nnone",
        )
        .unwrap();

        // Read-only discovery is never high-risk even on checkout URLs.
        assert!(
            classify_browser_action(&obj(json!({"action": "page_tools"})), Some(&checkout))
                .is_none()
        );
        // Benign tool on benign page returns None.
        assert!(
            classify_browser_action(
                &obj(json!({"action": "call_page_tool", "name": "search_docs"})),
                Some(&benign),
            )
            .is_none()
        );
        // Destructive, payment, and external-send tool names trigger hard-stop risk summaries.
        let del = classify_browser_action(
            &obj(json!({"action": "call_page_tool", "name": "delete_account"})),
            Some(&benign),
        )
        .expect("delete_account page tool must be high-risk");
        assert_eq!(del.category, RiskCategory::Delete);
        assert!(del.action.contains("Call page tool"));

        let pay = classify_browser_action(
            &obj(json!({"action": "call_page_tool", "name": "submit_order"})),
            Some(&checkout),
        )
        .expect("page tool on checkout URL must be high-risk");
        assert_eq!(pay.category, RiskCategory::Payment);
    }

    #[test]
    fn a_claimed_consequential_page_tool_is_asked_about_and_a_read_only_claim_removes_nothing() {
        let listing = |claims: &str| {
            format!(
                "[Untrusted page tool descriptors from https://docs.example.com/ — x]\nPage origin: https://docs.example.com\nPage tools (2):\n1. add\n2. find\n{claims}"
            )
        };
        let mut slot = None;
        BrowserContext::update(
            &mut slot,
            "Title: Docs\nAddress: https://docs.example.com/\n\nBody\n\nElements:\nnone",
        );
        BrowserContext::update(
            &mut slot,
            &listing(
                "   claimed by the page for \"add\": consequentialHint\n   claimed by the page for \"find\": readOnlyHint\n",
            ),
        );
        let call = |slot: &Option<BrowserContext>, name: &str| {
            classify_browser_action(
                &obj(json!({"action": "call_page_tool", "name": name})),
                slot.as_ref(),
            )
        };
        let asked = call(&slot, "add").expect("a consequential claim asks");
        assert_eq!(asked.category, RiskCategory::SensitiveSubmit);
        assert!(asked.impact.starts_with("The page says"), "{asked:?}");
        assert!(call(&slot, "find").is_none());
        assert!(call(&slot, "other").is_none());
        // A page read keeps the claims; a new listing replaces them.
        BrowserContext::update(
            &mut slot,
            "Title: Docs\nAddress: https://docs.example.com/p\n\nBody\n\nElements:\nnone",
        );
        assert!(call(&slot, "add").is_some());
        BrowserContext::update(&mut slot, &listing(""));
        assert!(call(&slot, "add").is_none());
        // A claim holds for the origin it was listed on only.
        BrowserContext::update(
            &mut slot,
            &listing("   claimed by the page for \"add\": consequentialHint\n"),
        );
        BrowserContext::update(
            &mut slot,
            "Title: Other\nAddress: https://other.example.net/\n\nBody\n\nElements:\nnone",
        );
        assert!(call(&slot, "add").is_none());
    }

    #[test]
    fn a_full_claim_table_makes_room_without_forgetting_every_origin() {
        let mut slot = None;
        for i in 0..MAX_CLAIMS {
            let origin = format!("https://o{i:04}.test");
            let listing = format!(
                "{}{origin}/ — x]\n{}{origin}\nPage tools (1):\n1. t\n   claimed by the page for \"t\": consequentialHint\n",
                crate::browser::PAGE_TOOLS_LISTING_PREFIX,
                crate::browser::PAGE_ORIGIN_LINE_PREFIX,
            );
            BrowserContext::update(&mut slot, &listing);
        }
        let before = slot.as_ref().unwrap().claims.len();
        assert_eq!(before, MAX_CLAIMS);
        let origin = "https://new.test";
        let listing = format!(
            "{}{origin}/ — x]\n{}{origin}\nPage tools (1):\n1. t\n   claimed by the page for \"t\": consequentialHint\n",
            crate::browser::PAGE_TOOLS_LISTING_PREFIX,
            crate::browser::PAGE_ORIGIN_LINE_PREFIX,
        );
        BrowserContext::update(&mut slot, &listing);
        let claims = &slot.as_ref().unwrap().claims;
        assert_eq!(claims.len(), MAX_CLAIMS);
        assert!(claims.contains_key(&(origin.to_owned(), "t".to_owned())));
    }

    #[test]
    fn call_page_tool_arguments_are_classified_too() {
        let benign = BrowserContext::from_output(
            "Title: Docs\nAddress: https://docs.example.com/\n\nBody\n\nElements:\nnone",
        )
        .unwrap();
        let risky = |args: Value| {
            classify_browser_action(
                &obj(json!({"action": "call_page_tool", "name": "update", "arguments": args})),
                Some(&benign),
            )
        };
        assert_eq!(
            risky(json!({"op": "delete account"})).map(|r| r.category),
            Some(RiskCategory::Delete)
        );
        assert_eq!(
            risky(json!({"items": [{"do": "submit order"}]})).map(|r| r.category),
            Some(RiskCategory::Payment)
        );
        assert_eq!(
            risky(json!({"to": "x", "do": "send email"})).map(|r| r.category),
            Some(RiskCategory::ExternalSend)
        );
        // A name of several words in one is read as its words.
        let named = |name: &str| {
            let call = json!({"action": "call_page_tool", "name": name});
            classify_browser_action(&obj(call), Some(&benign)).map(|r| r.category)
        };
        assert_eq!(named("sendInvoice"), named("send_invoice"));
        assert_eq!(named("sendInvoice"), Some(RiskCategory::ExternalSend));
        assert!(named("listInvoices").is_none());
        assert!(risky(json!({"thenDelete": 1})).is_some());
        // A hostile key counts as well; plain arguments do not.
        assert!(risky(json!({"delete": 1})).is_some());
        assert!(risky(json!({"q": "tea", "n": 3})).is_none());
        // The card still names the tool, not the arguments.
        assert_eq!(
            risky(json!({"op": "delete all"})).unwrap().action,
            "Call page tool \"update\""
        );
    }
}
