//! The app's Settings: a few pages, each with the sections that belong together on it. While it is
//! shown the window's sidebar has the list of the pages and the way back (`view`).
//!
//! Each read is a [`Resource`] under a key that starts `settings:`, asked when the screen is shown
//! and again when the service says it changed; each change is a `run` under `settings:run:<what>`
//! whose "Saved" or error shows by its control. What is typed lives in `App::forms`. The sections
//! with more in them are in `settings_*`.

use crate::app::{App, Screen};
use crate::claude_key;
use crate::controls::{self, words};
use crate::first_run;
use crate::forms::{self, Kind};
use crate::glass::{self, Glass};
use crate::icons::Glyph;
use crate::notify::{self, Policy as NotificationPolicy};
use crate::palettes;
use crate::resource::{Failure, Resource};
use crate::settings_backup as backup;
use crate::settings_devices as devices;
use crate::settings_helper as helper;
use crate::settings_import as import;
use crate::settings_quick as quick;
use crate::settings_shortcuts as shortcuts;
use crate::settings_updates as updates;
use crate::settings_vault as vault;
use crate::settings_voice as voice;
use crate::text_size;
use crate::times::{self, Calendar};
use crate::tokens::*;
use crate::zone::Zone;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use weft::{Act, Align, Cx, Edges, El, KeyEvent, Role, SchemeChoice, col, el, rich, row, span};

type V = El<App>;

/// How often the other devices are looked for again while Settings is shown (the page's 2 s).
pub const POLL: Duration = Duration::from_secs(2);

/// The scroller that holds every section.
pub const PAGE: &str = "settings-page";

pub const CHATGPT: &str = "settings:chatgpt";
/// The fold of the steps to Claude Code.
pub const CLAUDE_STEPS: &str = "settings:claude-steps";
pub const KEYCHAIN: &str = "settings:keychain";
pub const PROVIDER: &str = "settings:provider";
pub const PROVIDERS: &str = "settings:providers";
pub const LAN: &str = "settings:lan";
pub const HELPER: &str = "settings:helper";
pub const QUICK: &str = "settings:quick";
pub const SHORTCUTS: &str = "settings:shortcuts";
pub const UPDATE: &str = "settings:update";
pub const NOTIFICATIONS: &str = "settings:notifications";
/// How the last restore of a backup went.
pub const RESTORED: &str = "settings:restored";

/// The key a change is run under, where its "Saved" and its error are kept: `settings:run:<what>`.
pub fn run_key(what: &str) -> String {
    format!("settings:run:{what}")
}

const URL: &str = "settings:url";
const KEY: &str = "settings:key";
const PICTURES: &str = "settings:picture-model";
pub const PROFILE_ID: &str = "settings:profile:id";
pub const PROFILE_NAME: &str = "settings:profile:name";
pub const PROFILE_URL: &str = "settings:profile:url";
pub const PROFILE_MODEL: &str = "settings:profile:model";
pub const PROFILE_PICTURES: &str = "settings:profile:picture-model";
pub const PROFILE_KEY_INPUT: &str = "settings:profile:key";
const PROFILE_FIELDS: [&str; 6] = [
    PROFILE_ID,
    PROFILE_NAME,
    PROFILE_URL,
    PROFILE_MODEL,
    PROFILE_PICTURES,
    PROFILE_KEY_INPUT,
];
const PROFILE_SAVE: &str = "settings:run:profile-save";
const PROFILE_DELETE: &str = "settings:run:profile-delete";
const QUIET_START: &str = "settings:quiet-start";
const QUIET_END: &str = "settings:quiet-end";
const SAVE: &str = "settings:run:save";
const REMOVE: &str = "settings:run:remove";
const REMOVE_CLAUDE: &str = "settings:run:claude-remove";
/// Open while a saved Claude key is being replaced.
pub(crate) const REPLACE_KEY: &str = "settings:claude:replace";
const LOOK: &str = "settings:run:look";
const GLASS: &str = "settings:run:glass";
const SETS: &str = "settings:run:colours";
const TEXT: &str = "settings:run:text-size";
const SIGN: &str = "settings:run:chatgpt";
const NOTIFY_LEVEL: &str = "settings:run:notify-level";
const NOTIFY_DONE: &str = "settings:run:notify-done";
const NOTIFY_QUIET: &str = "settings:run:notify-quiet";
const NOTIFY_SNOOZE: &str = "settings:run:notify-snooze";
const REPORT: &str = "settings:run:report";

/// A section of a page of Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Appearance,
    About,
    Prompts,
    ChatGpt,
    Claude,
    ClaudePlan,
    Model,
    Devices,
    Helper,
    Quick,
    Voice,
    Shortcuts,
    Vault,
    Import,
    General,
    Updates,
    Backup,
    Notifications,
    Report,
}

/// A page of Settings: a row of the sidebar while Settings is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    General,
    Models,
    Notifications,
    Quick,
    Apps,
    Devices,
    Help,
}

impl Topic {
    pub const ALL: [Topic; 7] = [
        Topic::General,
        Topic::Models,
        Topic::Notifications,
        Topic::Quick,
        Topic::Apps,
        Topic::Devices,
        Topic::Help,
    ];

    /// What its row is keyed by (`settings-nav-<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Topic::General => "general",
            Topic::Models => "models",
            Topic::Notifications => "notifications",
            Topic::Quick => "quick",
            Topic::Apps => "apps",
            Topic::Devices => "devices",
            Topic::Help => "help",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Topic::General => "General",
            Topic::Models => "Models",
            Topic::Notifications => "Notifications",
            Topic::Quick => "Quick Ask and voice",
            Topic::Apps => "Other apps",
            Topic::Devices => "Devices",
            Topic::Help => "Updates and help",
        }
    }

    /// The line under the title.
    pub fn line(self) -> &'static str {
        match self {
            Topic::General => "How Bate looks, what bots know about you, and the prompts you keep.",
            Topic::Models => "What your bots think with. One of these is enough.",
            Topic::Notifications => "When Bate may interrupt you.",
            Topic::Quick => "Ask a bot from any app, and speak instead of typing.",
            Topic::Apps => "What bots may use on this Mac, and conversations from other apps.",
            Topic::Devices => "Bate from a phone or a tablet, and on this Mac.",
            Topic::Help => "The version you have, and what to send when something breaks.",
        }
    }

    pub fn glyph(self) -> Glyph {
        match self {
            Topic::General => Glyph::Gear,
            Topic::Models => Glyph::Cpu,
            Topic::Notifications => Glyph::Bell,
            Topic::Quick => Glyph::Bolt,
            Topic::Apps => Glyph::Command,
            Topic::Devices => Glyph::Devices,
            Topic::Help => Glyph::Info,
        }
    }

    /// Its sections, in the order they are shown.
    pub fn sections(self) -> &'static [Section] {
        match self {
            Topic::General => &[
                Section::Appearance,
                Section::About,
                Section::Prompts,
                Section::General,
            ],
            Topic::Models => &[
                Section::ChatGpt,
                Section::ClaudePlan,
                Section::Claude,
                Section::Model,
            ],
            Topic::Notifications => &[Section::Notifications],
            Topic::Quick => &[Section::Quick, Section::Voice],
            Topic::Apps => &[Section::Shortcuts, Section::Vault, Section::Import],
            Topic::Devices => &[Section::Devices, Section::Helper],
            Topic::Help => &[Section::Updates, Section::Backup, Section::Report],
        }
    }

    pub fn first(self) -> Section {
        self.sections()[0]
    }
}

impl Section {
    /// Every section, as the pages list them.
    pub const ALL: [Section; 19] = [
        Section::Appearance,
        Section::About,
        Section::Prompts,
        Section::General,
        Section::ChatGpt,
        Section::ClaudePlan,
        Section::Claude,
        Section::Model,
        Section::Notifications,
        Section::Quick,
        Section::Voice,
        Section::Shortcuts,
        Section::Vault,
        Section::Import,
        Section::Devices,
        Section::Helper,
        Section::Updates,
        Section::Backup,
        Section::Report,
    ];

    /// The page the section is on.
    pub fn topic(self) -> Topic {
        match self {
            Section::Appearance | Section::About | Section::Prompts | Section::General => {
                Topic::General
            }
            Section::ChatGpt | Section::ClaudePlan | Section::Claude | Section::Model => {
                Topic::Models
            }
            Section::Notifications => Topic::Notifications,
            Section::Quick | Section::Voice => Topic::Quick,
            Section::Shortcuts | Section::Vault | Section::Import => Topic::Apps,
            Section::Devices | Section::Helper => Topic::Devices,
            Section::Updates | Section::Backup | Section::Report => Topic::Help,
        }
    }

    /// What the group is keyed by (`group-<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::About => "about",
            Section::Prompts => "prompts",
            Section::General => "general",
            Section::ChatGpt => "chatgpt",
            Section::Claude => "claude",
            Section::ClaudePlan => "claude-plan",
            Section::Model => "model",
            Section::Devices => "devices",
            Section::Helper => "helper",
            Section::Quick => "quick",
            Section::Voice => "voice",
            Section::Shortcuts => "shortcuts",
            Section::Vault => "vault",
            Section::Import => "import",
            Section::Updates => "updates",
            Section::Backup => "backup",
            Section::Notifications => "notifications",
            Section::Report => "report",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::About => "About you",
            Section::Prompts => "Saved prompts",
            Section::General => "Sleep",
            Section::ChatGpt => "ChatGPT",
            Section::Claude => "Claude API key",
            Section::ClaudePlan => "Claude plan",
            Section::Model => "Model server",
            Section::Devices => "Other devices",
            Section::Helper => "Bate Helper",
            Section::Quick => "Quick Ask",
            Section::Voice => "Voice",
            Section::Shortcuts => "Shortcuts app",
            Section::Vault => "Notes vault",
            Section::Import => "Import conversations",
            Section::Updates => "Updates",
            Section::Backup => "Backup",
            Section::Notifications => "Notifications",
            Section::Report => "Bug report",
        }
    }
}

/// How the window is coloured: as the system is, or light, or dark (`Look` of the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    const ALL: [(&'static str, &'static str); 3] = [
        ("system", "Same as macOS"),
        ("light", "Light"),
        ("dark", "Dark"),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Look::System => "system",
            Look::Light => "light",
            Look::Dark => "dark",
        }
    }

    fn of(name: &str) -> Option<Look> {
        match name {
            "system" => Some(Look::System),
            "light" => Some(Look::Light),
            "dark" => Some(Look::Dark),
            _ => None,
        }
    }

    pub fn choice(self) -> SchemeChoice {
        match self {
            Look::System => SchemeChoice::System,
            Look::Light => SchemeChoice::Light,
            Look::Dark => SchemeChoice::Dark,
        }
    }
}

/// State of the inline create/edit form for a named model-server profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileForm {
    /// `None` when creating a new profile; `Some(id)` when editing an existing one.
    pub editing: Option<String>,
    /// Client-side validation error shown inside the form.
    pub error: Option<String>,
}

/// What this screen holds besides what `App::forms` and `State::pages` keep.
#[derive(Debug)]
pub struct Page {
    /// The section that was opened: its page is shown.
    pub current: Section,
    /// The screen Settings was opened from: Back goes there.
    from: Screen,
    /// The colours the person chose.
    pub look: Look,
    /// Where the set of colours is kept, beside `store`.
    set_store: Option<PathBuf>,
    /// Where how much is glass is kept, beside `store`.
    glass_store: Option<PathBuf>,
    /// Where the size of a conversation's words is kept, beside `store`.
    text_store: Option<PathBuf>,
    /// Where `look` is kept for the next time; none for a window that is not a person's.
    store: Option<PathBuf>,
    /// The Shortcut button waits for the next chord.
    pub recording: bool,
    /// The Hold to talk Shortcut button waits for the next chord.
    pub recording_talk: Option<voice::Which>,
    /// Counts the times the network was opened or closed: a pairing code of before is not shown.
    pub pairing: u32,
    /// Inline form for creating or editing a named model-server profile.
    pub profile_form: Option<ProfileForm>,
    /// What is open of the saved prompts.
    pub prompts: crate::settings_prompts::Page,
    /// Masked API key buffer for the inline profile form; wiped on submit, cancel, leave, and drop.
    pub profile_api_key: String,
    /// The sheet of a backup, and its passwords.
    pub backup: backup::Backup,
    /// How often the other devices are asked again while the screen is shown; none for a window
    /// that is not a person's (a picture, a test).
    every: Option<Duration>,
}

impl Default for Page {
    fn default() -> Page {
        Page {
            current: Section::Appearance,
            from: Screen::Today,
            look: Look::System,
            store: None,
            set_store: None,
            glass_store: None,
            text_store: None,
            recording: false,
            recording_talk: None,
            pairing: 0,
            profile_form: None,
            prompts: Default::default(),
            profile_api_key: String::new(),
            backup: backup::Backup::default(),
            every: None,
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        forms::wipe_string(&mut self.profile_api_key);
    }
}

impl Page {
    /// The other devices are looked for again every `every` while Settings is shown.
    pub fn poll_every(&mut self, every: Duration) {
        self.every = Some(every);
    }

    /// The colours chosen before are read from `file`, and those chosen from now on are kept there.
    pub fn keep_in(&mut self, file: PathBuf) {
        self.look = (std::fs::read_to_string(&file).ok())
            .and_then(|name| Look::of(name.trim()))
            .unwrap_or_default();
        let set = file.with_file_name("colours");
        // A file that is not there or says nothing known leaves the set the program has.
        if let Ok(id) = std::fs::read_to_string(&set) {
            palettes::choose(id.trim());
        }
        let glass = file.with_file_name("glass");
        if let Ok(name) = std::fs::read_to_string(&glass) {
            glass::choose(name.trim());
        }
        let text = file.with_file_name("text-size");
        if let Ok(size) = std::fs::read_to_string(&text) {
            text_size::choose(size.trim());
        }
        self.text_store = Some(text);
        self.glass_store = Some(glass);
        self.set_store = Some(set);
        self.store = Some(file);
    }

    fn choose(&mut self, look: Look) -> std::io::Result<()> {
        self.look = look;
        keep(self.store.as_deref(), look.name())
    }
}

/// Writes what was chosen for the next time; a window with no `file` keeps nothing.
pub(crate) fn keep(file: Option<&Path>, says: &str) -> std::io::Result<()> {
    let Some(file) = file else {
        return Ok(());
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, says)
}

/// Says by the row of `key` that the choice is kept, or why it holds for now only.
pub(crate) fn say_kept(app: &mut App, key: &'static str, kept: std::io::Result<()>) {
    match kept {
        Ok(()) => app.state.pages.saves.done(key, json!({})),
        Err(e) => app.state.pages.saves.failed(
            key,
            Failure {
                message: format!("It could not be kept for the next time: {e}"),
                ..Failure::default()
            },
        ),
    }
}

/// A read kept under `key`, asked now and again at each of `events`.
fn watch(app: &mut App, key: &str, command: &'static str, events: &'static [&'static str]) {
    app.watch(Resource::new(key, command, json!({}), events));
}

/// The resource of the other devices, which the poll asks for again.
pub fn lan_resource() -> Resource {
    Resource::new(LAN, "lan_status", json!({}), &[])
}

/// The screen is shown: what it needs is asked for (`State::watch`, keys start `settings:`).
pub fn enter(app: &mut App) -> Vec<String> {
    app.settings.recording = false;
    app.settings.recording_talk = None;
    crate::dictate::ask_language(app);
    app.settings.current = Section::Appearance;
    app.settings.profile_form = None;
    app.settings.prompts = Default::default();
    forms::wipe_string(&mut app.settings.profile_api_key);
    app.settings.backup.shut();
    watch(
        app,
        CHATGPT,
        "get_chatgpt",
        &["chatgpt_changed", "keychain_changed"],
    );
    watch(app, KEYCHAIN, "get_keychain", &["keychain_changed"]);
    watch(app, PROVIDER, "get_provider", &[]);
    watch(app, PROVIDERS, "list_providers", &[]);
    app.watch(lan_resource());
    watch(app, HELPER, "get_helper", &["helper_changed"]);
    watch(app, QUICK, "get_quick_ask", &["quick_ask_changed"]);
    watch(
        app,
        crate::settings_about::ABOUT,
        "get_about_you",
        &["about_you_changed"],
    );
    watch(
        app,
        crate::settings_prompts::PROMPTS,
        "list_saved_prompts",
        &["saved_prompts_changed"],
    );
    watch(
        app,
        crate::settings_general::AWAKE,
        "get_awake",
        &["awake_changed"],
    );
    watch(
        app,
        SHORTCUTS,
        "get_shortcuts_folder",
        &["shortcuts_folder_changed"],
    );
    watch(app, vault::VAULT, "get_vault", &["vault_changed"]);
    watch(app, import::IMPORT, "get_import", &["import_progress"]);
    watch(app, UPDATE, "get_update", &["update_changed"]);
    watch(app, RESTORED, "get_restored", &[]);
    watch(
        app,
        NOTIFICATIONS,
        "get_notifications",
        &["notifications_changed"],
    );
    Vec::new()
}

/// Settings is opened from `shown`, which is still the screen.
pub fn opened_from(app: &mut App, shown: Screen) {
    app.settings.from = shown;
}

/// The key of the row that leads back.
pub const BACK: &str = "settings-back";

/// The person is done with Settings: the screen it was opened from is shown again.
pub fn back(app: &mut App) {
    let to = app.settings.from;
    // A bot that is gone since leaves the chat with nothing in it.
    app.go(if to.of_bot() && app.state.open.is_none() {
        Screen::Today
    } else {
        to
    });
}

/// Settings is opened at `section`, from the palette or a link: its page is shown, from there.
pub fn open_at(app: &mut App, act: &mut Act, section: Section) {
    app.go(Screen::Settings);
    show(app, act, section);
}

/// Shows the page that has `section`, with the section at its top.
pub(crate) fn show(app: &mut App, act: &mut Act, section: Section) {
    let topic = section.topic();
    if topic == Topic::Models && app.settings.current.topic() != topic {
        crate::claude_plan::look(app);
    }
    app.settings.current = section;
    app.drawer = false;
    let group = format!("group-{}", section.id());
    if section == topic.first() {
        act.scroll_into_view(group);
    } else {
        forms::to_top(act, PAGE, group);
    }
}

/// The other devices are asked for again (they pair from their side). It does nothing unless
/// Settings is shown.
pub fn poll(app: &mut App) {
    if app.screen == Screen::Settings {
        app.watch(lan_resource());
    }
}

/// What the service said is in: a model server that was saved shows as the service has it, and
/// the key that was typed is not kept.
pub fn after_lines(app: &mut App) {
    if app.screen != Screen::Settings {
        return;
    }
    shortcuts::forget_when_saved(app);
    crate::settings_about::forget_when_saved(app);
    crate::settings_prompts::close_when_saved(app);
    vault::forget_when_saved(app);
    backup::after_lines(app);
    import::forget_when_saved(app);
    let saves = &app.state.pages.saves;
    if saves.saved(SAVE) || saves.saved(REMOVE) {
        app.forms.took(URL);
        app.forms.took(KEY);
    }
    if saves.saved(NOTIFY_QUIET) {
        app.forms.took(QUIET_START);
        app.forms.took(QUIET_END);
    }
    // The form may be another by now, or be written on in.
    if saves.saved(PROFILE_SAVE) && PROFILE_FIELDS.iter().all(|key| app.forms.as_sent(key)) {
        close_profile_form(app);
    }
}

// ---- What the sections are made of ----

/// "Loading…" until the service has answered, as `.note`.
pub fn loading(app: &App, k: &Tokens, key: &str) -> Option<V> {
    app.state
        .pages
        .loading(key)
        .then(|| forms::note(k, "Loading…"))
}

/// Why the read under `key` failed, as the group's own line.
pub fn load_problem(app: &App, k: &Tokens, key: &str) -> Option<V> {
    app.state.pages.error(key).map(|why| problem(k, why))
}

/// `.group-rows > p.error`: a line of its own in the group.
pub fn problem(k: &Tokens, why: &str) -> V {
    forms::error(k, why).pad_xy(0.0, SPACE_2)
}

/// A group's own line of the change under `key` that failed, if it did.
pub fn run_problem(app: &App, k: &Tokens, key: &str) -> Option<V> {
    app.state.pages.saves.error(key).map(|why| problem(k, why))
}

/// `.setting > .error`: a small line under the whole row.
pub fn under_row(k: &Tokens, why: &str) -> V {
    words(why, SIZE_SMALL, LEADING, k.danger)
        .role(Role::Alert)
        .pad_edges(Edges {
            top: 0.0,
            right: 0.0,
            bottom: SPACE_1,
            left: 0.0,
        })
}

/// A row with the error of the change under `key` below it.
pub fn with_error(app: &App, k: &Tokens, row: V, key: &str) -> V {
    match app.state.pages.saves.error(key) {
        Some(why) => col().child(row).child(under_row(k, why)),
        None => row,
    }
}

/// The control end of a row: "Saved" under `key` if it was, then the controls.
///
/// The controls sit in their own inner row so inserting "Saved" before them does not change
/// a keyed `weft-kit` control's parent-relative x and trigger a layout slide animation.
pub fn controls_of(app: &App, k: &Tokens, key: &str, items: Vec<V>) -> V {
    let mut end = row().gap(SPACE_2).align(Align::Center);
    if let Some(saved) = forms::saved(app, k, key) {
        end = end.child(saved);
    }
    end.child(row().gap(SPACE_2).align(Align::Center).children(items))
}

/// Words with `<code>` in them: `(false, "Open ")`, `(true, "path")`.
pub fn spans(k: &Tokens, parts: &[(bool, &str)], size: f32, line: f32, ink: weft::Color) -> V {
    let parts = parts.iter().map(|&(code, s)| {
        if code {
            // `code`: `max(.92em, --size-small)`, which is the small size at both of the page's.
            span(s.to_owned())
                .mono()
                .size(SIZE_SMALL)
                .background(k.fill())
        } else {
            span(s.to_owned())
        }
    });
    rich(parts)
        .role(Role::Text)
        .font_size(size)
        .line_height(line)
        .color(ink)
}

/// `.setting` whose hint has `<code>` in it: the name, the small lines under it, the controls.
pub fn rich_setting(k: &Tokens, what: &str, hint: V, control: V) -> V {
    let name = forms::named(words(what, SIZE_UI, LEADING, k.fg), vec![hint])
        .w(0.0)
        .grow(1.0);
    forms::beside(name, forms::name_min_w(0), control)
}

/// A setting's small line with `<code>` in it.
pub fn hint_spans(k: &Tokens, parts: &[(bool, &str)]) -> V {
    spans(k, parts, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// A button at the end of a settings row: small by itself.
pub fn small(k: &Tokens, key: &str, label: &str, kind: Kind, enabled: bool) -> V {
    forms::action(k, key, label, kind, true, enabled)
}

// ---- The screen ----

/// What is under the header (drawn by the sheet): the sections of the page that is shown. Each
/// page has a scroller of its own, which starts at its top.
pub fn screen(app: &App, cx: &Cx, k: &Tokens) -> V {
    let topic = app.settings.current.topic();
    let sections = topic.sections().iter().map(|s| section(app, cx, k, *s));
    let page = forms::page(PAGE, THREAD_W, forms::stack(sections.collect()));
    let shown = col()
        .key(format!("settings-{}", topic.id()))
        .grow(1.0)
        .h(0.0)
        .child(page)
        .children(backup::sheet(app, cx, k).into_iter().flatten());
    match app.settings.every {
        Some(every) => shown.on_interval(every.as_secs_f32(), poll),
        None => shown,
    }
}

fn section(app: &App, cx: &Cx, k: &Tokens, section: Section) -> V {
    match section {
        Section::Appearance => appearance(app, k),
        Section::About => crate::settings_about::group(cx, app, k),
        Section::Prompts => crate::settings_prompts::group(cx, app, k),
        Section::General => crate::settings_general::group(app, k),
        Section::ChatGpt => chatgpt(app, k),
        Section::Claude => claude(cx, app, k),
        Section::ClaudePlan => claude_plan(app, k),
        Section::Model => model(cx, app, k),
        // The paired devices follow their group, `--space-5` below it, as any group does.
        Section::Devices => col().gap(SPACE_5).children(devices::groups(app, k)),
        Section::Helper => helper::group(app, k),
        Section::Quick => quick::group(app, cx, k),
        Section::Voice => voice::group(app, cx, k),
        Section::Shortcuts => shortcuts::group(cx, app, k),
        Section::Vault => vault::group(app, k),
        Section::Import => import::group(app, cx, k),
        Section::Updates => updates::group(app, k),
        Section::Backup => backup::group(app, k),
        Section::Notifications => notifications(app, cx, k),
        Section::Report => report(app, k),
    }
}

/// The steps to Claude Code: folded for a person whose bots run on ChatGPT already, as they are
/// the longest thing on the page.
fn claude_plan(app: &App, k: &Tokens) -> V {
    let title = || words(crate::claude_plan::CHOICE, SIZE_UI, LEADING, k.fg);
    let steps = || crate::claude_plan::steps(app, k, None).pad_xy(0.0, SPACE_2);
    let signed_in =
        (app.state.pages.value::<first_run::ChatGpt>(CHATGPT)).is_some_and(|c| c.signed_in);
    let rows = if signed_in {
        let open = app.forms.is_open(CLAUDE_STEPS);
        let head = row()
            .gap(SPACE_2)
            .align(Align::Center)
            .min_h(FIELD_H)
            .radius(RADIUS_S)
            .child(controls::chevron(open, k.fg_muted))
            .child(title());
        vec![controls::fold(
            CLAUDE_STEPS,
            head,
            open,
            |app: &mut App, to| app.forms.set_open(CLAUDE_STEPS, to),
            steps,
        )]
    } else {
        vec![title().pad_xy(0.0, SPACE_2), steps()]
    };
    forms::group(
        k,
        Section::ClaudePlan.id(),
        Section::ClaudePlan.title(),
        rows,
    )
}

// ---- Appearance ----

fn appearance(app: &App, k: &Tokens) -> V {
    let choose = controls::segments(
        k,
        weft_kit::Segmented::new(
            "settings-look",
            "Light or dark",
            Look::ALL.map(|(_, says)| says),
        )
        .selected((Look::ALL.iter()).position(|&(name, _)| name == app.settings.look.name()))
        .on_select(|app: &mut App, act, at| {
            let Some(look) = Look::of(Look::ALL[at].0) else {
                return;
            };
            if app.settings.look == look {
                return;
            }
            // Nothing is asked of the service: the colours are the window's own.
            let kept = app.settings.choose(look);
            crate::window::repaint(app, act);
            say_kept(app, LOOK, kept);
        }),
    );
    let row = forms::setting(
        k,
        "Light or dark",
        Some("Every Bate window changes at once."),
        controls_of(app, k, LOOK, vec![choose]),
    );
    forms::group(
        k,
        Section::Appearance.id(),
        Section::Appearance.title(),
        vec![
            with_error(app, k, row, LOOK),
            see_through(app, k),
            chat_text(app, k),
            sets(app, k),
        ],
    )
}

/// How much of the window lets the desktop through.
fn see_through(app: &App, k: &Tokens) -> V {
    let choose = controls::segments(
        k,
        weft_kit::Segmented::new(
            "settings-glass",
            "See-through",
            Glass::ALL.map(Glass::title),
        )
        .selected((Glass::ALL.iter()).position(|&one| one == glass::chosen()))
        .on_select(|app: &mut App, act, at| {
            let to = Glass::ALL[at];
            if to == glass::chosen() {
                return;
            }
            glass::choose(to.name());
            crate::window::repaint(app, act);
            let kept = keep(app.settings.glass_store.as_deref(), to.name());
            say_kept(app, GLASS, kept);
        }),
    );
    let row = forms::setting(
        k,
        "See-through",
        Some("How much of the window shows the desktop, blurred, behind it."),
        controls_of(app, k, GLASS, vec![choose]),
    );
    with_error(app, k, row, GLASS)
}

/// How large the words of a conversation are.
fn chat_text(app: &App, k: &Tokens) -> V {
    let names: [String; text_size::STEPS.len()] = std::array::from_fn(text_size::name);
    let choose = controls::segments(
        k,
        weft_kit::Segmented::new(
            "settings-text",
            "Text in a chat",
            names.each_ref().map(String::as_str),
        )
        .selected(Some(text_size::chosen()))
        .on_select(text_size::set),
    );
    let row = forms::setting(
        k,
        "Text in a chat",
        Some("Messages, replies and the message box. ⌘+ and ⌘− change it from anywhere."),
        controls_of(app, k, TEXT, vec![choose]),
    );
    with_error(app, k, row, TEXT)
}

pub(crate) fn keep_text_size(app: &mut App, name: &str) {
    let kept = keep(app.settings.text_store.as_deref(), name);
    say_kept(app, TEXT, kept);
}

/// How wide a set of colours stands: five on the page's card.
const SET_W: f32 = (THREAD_W - 2.0 * SPACE_4 - 4.0 * SPACE_2) / 5.0;

fn choose_set(app: &mut App, act: &mut Act, at: usize) {
    if at == palettes::chosen() {
        return;
    }
    let id = palettes::ALL[at].id;
    palettes::choose(id);
    crate::window::repaint(app, act);
    let kept = keep(app.settings.set_store.as_deref(), id);
    say_kept(app, SETS, kept);
}

/// The sets of colours, one of them chosen; the arrows choose too, as in any such row.
fn sets(app: &App, k: &Tokens) -> V {
    let chosen = palettes::chosen();
    let count = palettes::ALL.len();
    let cells = palettes::ALL.iter().enumerate().map(|(at, set)| {
        let on = at == chosen;
        let cell = controls::button(k, format!("settings-set:{at}"), set.name, false);
        controls::filled(cell, on.then_some(k.bg_current))
            .role(Role::Radio)
            .checked(on)
            .a11y_position(at, count)
            .w(SET_W)
            .pad(SPACE_2)
            .radius(RADIUS_M)
            .hover_fill(if on { k.bg_current } else { k.bg_hover })
            .on_press_with(move |app: &mut App, act: &mut Act| choose_set(app, act, at))
            .child(
                col()
                    .w_full()
                    .gap(SPACE_1)
                    .child(sample(&Tokens::painted(k.scheme, set)))
                    .child(words(set.name, SIZE_SMALL, LEADING_SMALL, k.fg)),
            )
    });
    let group = weft::wrap_row()
        .key("settings-set")
        .role(Role::RadioGroup)
        .label("Colours")
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .children(cells)
        .on_key_with(move |app: &mut App, act: &mut Act, ev: &KeyEvent| {
            if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
                return false;
            }
            let to = match ev.key.as_str() {
                "ArrowLeft" | "ArrowUp" => (chosen + count - 1) % count,
                "ArrowRight" | "ArrowDown" => (chosen + 1) % count,
                "Home" => 0,
                "End" => count - 1,
                _ => return false,
            };
            choose_set(app, act, to);
            act.focus(format!("settings-set:{to}"));
            true
        });
    let name = forms::setting(
        k,
        "Colours",
        Some("The window, your messages and the main button."),
        controls_of(app, k, SETS, Vec::new()),
    );
    with_error(
        app,
        k,
        col().child(name).child(group.pad_xy(0.0, SPACE_2)),
        SETS,
    )
}

/// A window drawn small in the colours `of`: the sidebar and the page, a message of the person's
/// and the main button.
fn sample(of: &Tokens) -> V {
    let bar = |w: f32, ink| el().size(w, SPACE_1).radius(SPACE_0).fill(ink);
    let side = col()
        .w(ROW_H)
        .pad(SPACE_2)
        .gap(SPACE_1)
        .fill(of.bg_side)
        .child(bar(SPACE_4, of.fg_muted))
        .child(bar(SPACE_5 - SPACE_1, of.fg))
        .child(bar(SPACE_3, of.fg_muted));
    let message = el()
        .size(SPACE_6, SPACE_3)
        .radius(RADIUS_S)
        .fill(of.bubble_user);
    let button = el().size(SPACE_5, SPACE_3).radius(RADIUS_S).fill(of.lit);
    let page = col()
        .grow(1.0)
        .pad(SPACE_2)
        .gap(SPACE_1)
        .child(row().justify(weft::Justify::End).child(message))
        .child(bar(SPACE_6, of.fg))
        .child(el().grow(1.0))
        .child(button);
    row()
        .h(ROW_H_L + SPACE_5)
        .radius(RADIUS_S)
        .clip()
        .fill(of.bg)
        .child(side)
        .child(page)
}

// ---- ChatGPT ----

#[derive(Debug, Deserialize)]
struct Keychain {
    refused: bool,
}

/// The line that shows only while macOS has refused the service its secrets.
fn keychain_notice(app: &App, k: &Tokens) -> Option<V> {
    let refused = app.state.pages.value::<Keychain>(KEYCHAIN)?.refused;
    refused.then(|| {
        weft::wrap_row()
            .role(Role::Status)
            .gap(SPACE_2)
            .align(Align::Center)
            .pad_xy(0.0, SPACE_2)
            .child(words(
                "Bate asks macOS again only when you say so.",
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ))
            .child(
                small(k, "settings-ask-keychain", "Ask again", Kind::Fill, true).on_press(
                    |app: &mut App| {
                        app.run(&run_key("keychain"), "ask_keychain", json!({}), &[KEYCHAIN]);
                    },
                ),
            )
    })
}

fn chatgpt(app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, CHATGPT));
    rows.extend(load_problem(app, k, CHATGPT));
    rows.extend(keychain_notice(app, k));
    let sign = app.state.pages.value::<first_run::ChatGpt>(CHATGPT);
    let waiting = sign.as_ref().and_then(|c| c.signing_in.as_deref());
    match sign.as_ref().map(|c| c.signed_in) {
        Some(true) => {
            let mut buttons = vec![
                small(k, "settings-sign-out", "Sign out", Kind::Fill, true).on_press(
                    |app: &mut App| {
                        app.run(SIGN, "sign_out_chatgpt", json!({}), &[CHATGPT]);
                    },
                ),
            ];
            if waiting.is_none() {
                buttons.push(first_run::another_account(
                    k,
                    "settings-another",
                    "Use another account",
                    SIGN,
                ));
            }
            rows.push(forms::setting(
                k,
                "Signed in",
                Some(if claude_saved(app) {
                    "Every bot runs on your ChatGPT plan, not on your Claude key."
                } else {
                    "Every bot runs on your ChatGPT plan, not on the model server."
                }),
                forms::actions(buttons),
            ));
        }
        Some(false) if waiting.is_none() => {
            let mut buttons = vec![
                small(
                    k,
                    "settings-sign-in",
                    "Sign in with ChatGPT",
                    Kind::Primary,
                    true,
                )
                .on_press(|app: &mut App| {
                    claude_key::end(app);
                    app.sign_in(SIGN, "sign_in_chatgpt", json!({}));
                }),
            ];
            if sign.as_ref().is_some_and(|c| c.registered) {
                buttons.push(first_run::another_account(
                    k,
                    "settings-another",
                    "Use another account",
                    SIGN,
                ));
            }
            rows.push(forms::setting(
                k,
                "Not signed in",
                Some(if claude_saved(app) {
                    "Bots without a profile or an installed agent then run on your ChatGPT plan, \
                     not on your Claude key. The sign-in happens in your browser."
                } else {
                    "Bots then run on your ChatGPT plan. The sign-in happens in your browser."
                }),
                forms::actions(buttons),
            ));
        }
        _ => {}
    }
    if let Some(url) = waiting {
        let reusing = sign.as_ref().is_some_and(|c| c.reusing);
        let tile = first_run::chatgpt_waiting(k, None, "settings", SIGN, url, reusing);
        rows.push(col().pad_xy(0.0, SPACE_2).child(tile));
    }
    rows.extend(run_problem(app, k, &run_key("keychain")));
    rows.extend(run_problem(app, k, SIGN));
    forms::group(k, Section::ChatGpt.id(), Section::ChatGpt.title(), rows)
}

// ---- Claude API key ----

/// Whether the saved model server is Anthropic's, with a key.
fn claude_saved(app: &App) -> bool {
    app.state
        .pages
        .value::<Provider>(PROVIDER)
        .is_some_and(|provider| {
            let url = provider.url.as_deref().filter(|_| !provider.from_env);
            url.is_some_and(claude_key::is_anthropic) && provider.has_key
        })
}

/// A saved key with its two changes, or the fields that add one. The key is the model server's:
/// there is one of the two at a time.
fn claude(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, PROVIDER));
    rows.extend(load_problem(app, k, PROVIDER));
    if let Some(provider) = app.state.pages.value::<Provider>(PROVIDER) {
        let signed_in = app
            .state
            .pages
            .value::<first_run::ChatGpt>(CHATGPT)
            .is_some_and(|c| c.signed_in);
        let url = provider.url.as_deref().filter(|_| !provider.from_env);
        let saved = claude_saved(app);
        if saved && !app.forms.is_open(REPLACE_KEY) {
            let hint = if signed_in {
                "Not used while you are signed in to ChatGPT."
            } else {
                "Bots without a model server profile or an installed agent use it. Anthropic \
                 bills you for what the key uses."
            };
            let replace = small(k, "settings-claude-replace", "Replace", Kind::Fill, true)
                .on_press(|app: &mut App| app.forms.set_open(REPLACE_KEY, true));
            let remove = small(k, "settings-claude-remove", "Remove", Kind::Fill, true).on_press(
                |app: &mut App| {
                    claude_key::end(app);
                    app.run(
                        REMOVE_CLAUDE,
                        "set_provider",
                        json!({"url": ""}),
                        &[PROVIDER, first_run::PROVIDER],
                    );
                },
            );
            // Two buttons under the words: beside them they leave no room in a narrow window.
            rows.push(forms::setting_wide(
                k,
                "Key saved",
                Some(hint),
                row().gap(SPACE_2).child(replace).child(remove),
            ));
        } else {
            let hint = if signed_in {
                Some("Not used while you are signed in to ChatGPT.")
            } else if url.is_some() && !saved {
                Some("Saving a key here replaces the model server below.")
            } else {
                None
            };
            rows.extend(hint.map(|hint| forms::note(k, hint).pad_xy(0.0, SPACE_1)));
            rows.push(claude_key::form(cx, app, k).pad_xy(0.0, SPACE_2));
            if saved {
                rows.push(
                    forms::actions(vec![
                        forms::action(
                            k,
                            "settings-claude-cancel",
                            "Cancel",
                            Kind::Fill,
                            false,
                            true,
                        )
                        .on_press(|app: &mut App| {
                            claude_key::end(app);
                            app.forms.set_open(REPLACE_KEY, false);
                        }),
                    ])
                    .pad_xy(0.0, SPACE_2),
                );
            }
        }
    }
    rows.extend(run_problem(app, k, REMOVE_CLAUDE));
    rows.extend(crate::shell::models_notice(app, k));
    forms::group(k, Section::Claude.id(), Section::Claude.title(), rows)
}

// ---- Model server ----

#[derive(Debug, Deserialize)]
struct Provider {
    url: Option<String>,
    #[serde(rename = "hasKey")]
    has_key: bool,
    #[serde(rename = "fromEnv")]
    from_env: bool,
    #[serde(default, rename = "pictureModel")]
    picture_model: Option<String>,
}

/// A saved model-server profile returned by `list_providers`.
///
/// Holds strictly non-secret fields; raw API keys are never parsed or stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderProfile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub default_model: Option<String>,
    /// The model that makes pictures there.
    pub picture_model: Option<String>,
    pub has_key: bool,
}

/// Parses a `list_providers` response (`{ "providers": [...] }`).
///
/// Only non-secret metadata fields are read; any secret/key fields and malformed rows are ignored.
pub fn parse_provider_profiles(value: &Value) -> Vec<ProviderProfile> {
    value
        .get("providers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    let id = obj.get("id")?.as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let name = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(id)
                        .to_owned();
                    let url = obj
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    let default_model = obj
                        .get("defaultModel")
                        .or_else(|| obj.get("default_model"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let picture_model = obj
                        .get("pictureModel")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let has_key = obj
                        .get("hasKey")
                        .or_else(|| obj.get("has_key"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    Some(ProviderProfile {
                        id: id.to_owned(),
                        name,
                        url,
                        default_model,
                        picture_model,
                        has_key,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Validates and builds the `set_provider_profile` JSON request payload.
pub fn provider_profile_payload(
    id: &str,
    name: &str,
    url: &str,
    default_model: &str,
    picture_model: &str,
    api_key: &str,
) -> Result<Value, String> {
    let id = id.trim();
    if id.is_empty()
        || id.len() > 40
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(
            "Profile ID must be 1 to 40 lowercase letters, digits, `-`, or `_`.".to_owned(),
        );
    }
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.contains(char::is_control) {
        return Err("Profile name must be 1 to 80 characters on one line.".to_owned());
    }
    let url = url.trim();
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or("");
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || url.contains(char::is_whitespace) || url.contains(char::is_control) {
        return Err("URL must be an http:// or https:// address with a host.".to_owned());
    }
    let model = default_model.trim();
    if model.chars().count() > 200 || model.contains(char::is_control) {
        return Err("Default model must be at most 200 characters on one line.".to_owned());
    }
    let pictures = picture_model.trim();
    if pictures.chars().count() > 200 || pictures.contains(char::is_control) {
        return Err("Picture model must be at most 200 characters on one line.".to_owned());
    }
    if api_key.contains(char::is_control) {
        return Err("API key must be on one line.".to_owned());
    }
    let mut fields = serde_json::Map::new();
    fields.insert("providerId".to_owned(), json!(id));
    fields.insert("name".to_owned(), json!(name));
    fields.insert("url".to_owned(), json!(url));
    if model.is_empty() {
        fields.insert("defaultModel".to_owned(), Value::Null);
    } else {
        fields.insert("defaultModel".to_owned(), json!(model));
    }
    let pictures = (!pictures.is_empty()).then_some(pictures);
    fields.insert("pictureModel".to_owned(), json!(pictures));
    let trimmed_key = api_key.trim();
    if !trimmed_key.is_empty() {
        fields.insert("apiKey".to_owned(), json!(trimmed_key));
    }
    Ok(Value::Object(fields))
}

fn open_add_profile_form(app: &mut App) {
    app.state.pages.saves.clear(PROFILE_SAVE);
    app.state.pages.saves.edit(PROFILE_SAVE);
    app.forms.set(PROFILE_ID, "");
    app.forms.set(PROFILE_NAME, "");
    app.forms.set(PROFILE_URL, "");
    app.forms.set(PROFILE_MODEL, "");
    app.forms.set(PROFILE_PICTURES, "");
    forms::wipe_string(&mut app.settings.profile_api_key);
    app.settings.profile_form = Some(ProfileForm {
        editing: None,
        error: None,
    });
}

fn open_edit_profile_form(app: &mut App, profile: &ProviderProfile) {
    app.state.pages.saves.clear(PROFILE_SAVE);
    app.state.pages.saves.edit(PROFILE_SAVE);
    app.forms.set(PROFILE_ID, &profile.id);
    app.forms.set(PROFILE_NAME, &profile.name);
    app.forms.set(PROFILE_URL, &profile.url);
    app.forms.set(
        PROFILE_MODEL,
        profile.default_model.as_deref().unwrap_or(""),
    );
    app.forms.set(
        PROFILE_PICTURES,
        profile.picture_model.as_deref().unwrap_or(""),
    );
    forms::wipe_string(&mut app.settings.profile_api_key);
    app.settings.profile_form = Some(ProfileForm {
        editing: Some(profile.id.clone()),
        error: None,
    });
}

fn close_profile_form(app: &mut App) {
    app.settings.profile_form = None;
    forms::wipe_string(&mut app.settings.profile_api_key);
    for key in PROFILE_FIELDS {
        app.forms.forget(key);
    }
}

fn save_profile_form(app: &mut App) {
    let Some(editing) = app
        .settings
        .profile_form
        .as_ref()
        .map(|f| f.editing.clone())
    else {
        return;
    };
    let id = editing
        .as_deref()
        .unwrap_or_else(|| app.forms.value(PROFILE_ID, ""))
        .to_owned();
    let name = app.forms.value(PROFILE_NAME, "").to_owned();
    let url = app.forms.value(PROFILE_URL, "").to_owned();
    let model = app.forms.value(PROFILE_MODEL, "").to_owned();
    let pictures = app.forms.value(PROFILE_PICTURES, "").to_owned();
    let key = &app.settings.profile_api_key;
    let result = provider_profile_payload(&id, &name, &url, &model, &pictures, key);
    match result {
        Ok(fields) => {
            // The typed key stays until the save succeeds, so a refusal can be retried.
            if let Some(form) = &mut app.settings.profile_form {
                form.error = None;
            }
            app.state.pages.saves.edit(PROFILE_SAVE);
            app.forms.send(&PROFILE_FIELDS);
            app.run(PROFILE_SAVE, "set_provider_profile", fields, &[PROVIDERS]);
        }
        Err(why) => {
            if let Some(form) = &mut app.settings.profile_form {
                form.error = Some(why);
            }
        }
    }
}

fn provider_profiles_panel(cx: &Cx, app: &App, k: &Tokens, profiles: &[ProviderProfile]) -> V {
    let mut header = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            words("Saved profiles", SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .weight(500)
                .w(0.0)
                .grow(1.0),
        )
        .child(
            small(k, "settings-provider-add", "Add profile", Kind::Fill, true)
                .on_press(|app: &mut App| open_add_profile_form(app)),
        );
    if let Some(saved) =
        forms::saved(app, k, PROFILE_SAVE).or_else(|| forms::saved(app, k, PROFILE_DELETE))
    {
        header = header.child(saved);
    }
    let mut section = col()
        .key("settings-provider-profiles")
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_2)
        .child(header);
    for profile in profiles {
        let mut title_row = row()
            .gap(SPACE_2)
            .align(Align::Center)
            .child(words(&profile.name, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
        if profile.has_key {
            title_row = title_row.child(controls::tag(k, "Key saved", weft_kit::Tone::Neutral));
        }
        let edit_profile = profile.clone();
        let delete_id = profile.id.clone();
        let actions = row()
            .gap(SPACE_2)
            .align(Align::Center)
            .shrink(0.0)
            .child(
                small(
                    k,
                    &format!("settings-provider-edit-{}", profile.id),
                    "Edit",
                    Kind::Fill,
                    true,
                )
                .on_press(move |app: &mut App| open_edit_profile_form(app, &edit_profile)),
            )
            .child(
                small(
                    k,
                    &format!("settings-provider-delete-{}", profile.id),
                    "Delete",
                    Kind::Danger,
                    true,
                )
                .on_press(move |app: &mut App| {
                    if app
                        .settings
                        .profile_form
                        .as_ref()
                        .and_then(|f| f.editing.as_deref())
                        == Some(delete_id.as_str())
                    {
                        close_profile_form(app);
                    }
                    app.state.pages.saves.edit(PROFILE_DELETE);
                    app.run(
                        PROFILE_DELETE,
                        "delete_provider_profile",
                        json!({"providerId": delete_id}),
                        &[PROVIDERS],
                    );
                }),
            );
        let subtitle = match (&profile.default_model, profile.url.is_empty()) {
            (Some(model), false) => format!("{} · {model}", profile.url),
            (Some(model), true) => model.clone(),
            (None, _) => profile.url.clone(),
        };
        let subtitle =
            (!subtitle.is_empty()).then(|| words(subtitle, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
        section = section.child(
            row()
                .key(format!("settings-provider-profile-{}", profile.id))
                .pad(SPACE_3)
                .gap(SPACE_3)
                .align(Align::Start)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .child(
                    forms::named(title_row, subtitle.into_iter().collect())
                        .w(0.0)
                        .grow(1.0),
                )
                .child(actions),
        );
    }
    if let Some(form) = &app.settings.profile_form {
        let is_edit = form.editing.is_some();
        let heading = if let Some(id) = &form.editing {
            format!("Edit profile ({id})")
        } else {
            "New profile".to_owned()
        };
        let mut card = col()
            .key("settings-provider-form")
            .pad(SPACE_3)
            .gap(PART_GAP)
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .child(words(heading, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
        if !is_edit {
            card = card.child(
                col()
                    .gap(SPACE_1)
                    .child(words("Profile ID", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(app, k, PROFILE_ID, "Profile ID", "")
                            .placeholder("local-server")
                            .max_len(40)
                            .on_submit(|app: &mut App, _| save_profile_form(app))
                            .build(cx)
                            .w_full(),
                    ),
            );
        }
        card = card
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Name", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(app, k, PROFILE_NAME, "Profile name", "")
                            .placeholder("Local server")
                            .max_len(80)
                            .on_submit(|app: &mut App, _| save_profile_form(app))
                            .build(cx)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("URL", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(app, k, PROFILE_URL, "Profile URL", "")
                            .placeholder("http://127.0.0.1:1234/v1")
                            .on_submit(|app: &mut App, _| save_profile_form(app))
                            .build(cx)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Default model (optional)", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(app, k, PROFILE_MODEL, "Default model", "")
                            .placeholder("optional")
                            .max_len(200)
                            .on_submit(|app: &mut App, _| save_profile_form(app))
                            .build(cx)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("Picture model (optional)", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::field(app, k, PROFILE_PICTURES, "Picture model", "")
                            .placeholder("for a server that makes pictures")
                            .max_len(200)
                            .on_submit(|app: &mut App, _| save_profile_form(app))
                            .build(cx)
                            .w_full(),
                    ),
            )
            .child(
                col()
                    .gap(SPACE_1)
                    .child(words("API key (optional)", SIZE_UI, LEADING, k.fg))
                    .child(
                        forms::secret_field(
                            k,
                            PROFILE_KEY_INPUT,
                            "Profile API key",
                            &app.settings.profile_api_key,
                            |app: &mut App, _, new| {
                                app.state.pages.saves.edit(PROFILE_SAVE);
                                app.settings.profile_api_key.clear();
                                app.settings.profile_api_key.push_str(new);
                                app.forms.touch(PROFILE_KEY_INPUT);
                            },
                        )
                        .placeholder(if is_edit {
                            "(blank keeps the key while the server is the same)"
                        } else {
                            "optional"
                        })
                        .on_submit(|app: &mut App, _| save_profile_form(app))
                        .build(cx)
                        .w_full(),
                    ),
            );
        if let Some(why) = &form.error {
            card = card.child(problem(k, why));
        }
        if let Some(err) = run_problem(app, k, PROFILE_SAVE) {
            card = card.child(err);
        }
        card = card.child(forms::actions(vec![
            forms::action(
                k,
                "settings-provider-cancel",
                "Cancel",
                Kind::Ghost,
                true,
                true,
            )
            .on_press(|app: &mut App| close_profile_form(app)),
            forms::action(
                k,
                "settings-provider-save",
                "Save profile",
                Kind::Primary,
                true,
                true,
            )
            .on_press(|app: &mut App| save_profile_form(app)),
        ]));
        section = section.child(card);
    }
    if let Some(err) = run_problem(app, k, PROFILE_DELETE) {
        section = section.child(err);
    }
    section
}

/// Renders a compact list of saved model-server profiles, or `None` when `profiles` is empty.
pub fn provider_profiles_section(k: &Tokens, profiles: &[ProviderProfile]) -> Option<V> {
    if profiles.is_empty() {
        return None;
    }
    let items: Vec<V> = profiles
        .iter()
        .map(|profile| {
            let mut header = row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(words(&profile.name, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
            if profile.has_key {
                header = header.child(controls::tag(k, "Key saved", weft_kit::Tone::Neutral));
            }
            let subtitle = match (&profile.default_model, profile.url.is_empty()) {
                (Some(model), false) => format!("{} · {model}", profile.url),
                (Some(model), true) => model.clone(),
                (None, _) => profile.url.clone(),
            };
            let subtitle = (!subtitle.is_empty())
                .then(|| words(subtitle, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
            forms::named(header, subtitle.into_iter().collect())
                .key(format!("settings-provider-profile-{}", profile.id))
                .pad(SPACE_3)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
        })
        .collect();
    Some(
        col()
            .key("settings-provider-profiles")
            .pad_xy(0.0, SPACE_2)
            .gap(SPACE_2)
            .child(words("Saved profiles", SIZE_SMALL, LEADING_SMALL, k.fg_muted).weight(500))
            .children(items),
    )
}

/// The room weft keeps at each end of a field's line for the caret, inside its padding.
pub const CARET_ROOM: f32 = 2.0;

fn edit_model_field(app: &mut App, key: &str, new: &str) {
    app.state.pages.saves.edit(SAVE);
    app.state.pages.saves.edit(REMOVE);
    app.forms.set(key, new);
}

/// A text field whose edit takes the "Saved" of the change `saves` away.
fn typed_field(app: &App, k: &Tokens, key: &'static str, label: &str, saved: &str) -> forms::Field {
    forms::field(app, k, key, label, saved)
        .on_change(move |app: &mut App, _, new| edit_model_field(app, key, new))
}

/// Saves the server and the key as typed: a key left empty keeps the saved one.
fn save(app: &mut App) {
    let Some(provider) = app.state.pages.value::<Provider>(PROVIDER) else {
        return;
    };
    let url = app
        .forms
        .value(URL, server_url(app, &provider))
        .trim()
        .to_owned();
    // An empty address over a saved Claude key would remove it: that is what Remove is for.
    if url.is_empty() && claude_saved(app) {
        return;
    }
    let key = app.forms.value(KEY, "").trim().to_owned();
    let pictures = app
        .forms
        .value(PICTURES, picture_model(app, &provider))
        .trim()
        .to_owned();
    claude_key::end(app);
    app.forms.send(&[URL, KEY]);
    app.run(
        SAVE,
        "set_provider",
        json!({"url": url, "key": key, "pictureModel": pictures}),
        &[PROVIDER, first_run::PROVIDER],
    );
}

/// The address of the saved model server. A saved Claude key is not one of them: it has its own
/// section, and is not shown twice.
fn server_url<'a>(app: &App, provider: &'a Provider) -> &'a str {
    match provider.url.as_deref() {
        Some(url) if !claude_saved(app) => url,
        _ => "",
    }
}

/// The model that makes pictures on the saved model server.
fn picture_model<'a>(app: &App, provider: &'a Provider) -> &'a str {
    match provider.picture_model.as_deref() {
        Some(model) if !claude_saved(app) => model,
        _ => "",
    }
}

fn model(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, PROVIDER));
    rows.extend(load_problem(app, k, PROVIDER));
    if let Some(provider) = app.state.pages.value::<Provider>(PROVIDER) {
        let claude = claude_saved(app);
        if claude {
            rows.push(
                forms::note(k, "Saving a server here replaces the Claude key above.")
                    .pad_xy(0.0, SPACE_1),
            );
        }
        let url = typed_field(app, k, URL, "URL", server_url(app, &provider))
            .placeholder("http://127.0.0.1:1234/v1")
            .on_submit(|app: &mut App, _| save(app))
            .build(cx);
        let place = match (provider.has_key && !claude, provider.from_env) {
            (true, true) => "(key from the environment)",
            (true, false) => "(key saved; enter new to change)",
            _ => "optional",
        };
        let key = typed_field(app, k, KEY, "API key", "")
            .masked(true)
            .placeholder(place)
            .on_submit(|app: &mut App, _| save(app))
            .build(cx);
        rows.push(with_error(
            app,
            k,
            forms::setting_wide(
                k,
                "URL",
                Some("For when you are not signed in to ChatGPT. http:// or https:// with a host, and no user name, password or query."),
                url,
            ),
            SAVE,
        ));
        rows.push(forms::setting_wide(
            k,
            "API key",
            Some("Optional. A saved key is never shown again; enter a new one to change it."),
            key,
        ));
        let pictures = typed_field(
            app,
            k,
            PICTURES,
            "Picture model",
            picture_model(app, &provider),
        )
        .placeholder("optional")
        .max_len(200)
        .on_submit(|app: &mut App, _| save(app))
        .build(cx);
        rows.push(forms::setting_wide(
            k,
            "Picture model",
            Some("The model that makes pictures, for a server that can. Without one, bots make none."),
            pictures,
        ));
        let ready = !claude || !app.forms.value(URL, "").trim().is_empty();
        let button = forms::action(k, "settings-save", "Save", Kind::Primary, false, ready);
        let mut buttons = vec![if ready {
            button.on_press(|app: &mut App| save(app))
        } else {
            button
        }];
        if provider.has_key && !provider.from_env && !claude {
            let url = provider.url.clone();
            buttons.push(
                forms::action(
                    k,
                    "settings-remove-key",
                    "Remove key",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(move |app: &mut App| {
                    claude_key::end(app);
                    app.forms.send(&[URL, KEY]);
                    app.run(
                        REMOVE,
                        "set_provider",
                        json!({"url": url, "key": Value::Null}),
                        &[PROVIDER, first_run::PROVIDER],
                    );
                }),
            );
        }
        let saved = forms::saved(app, k, SAVE).or_else(|| forms::saved(app, k, REMOVE));
        buttons.extend(saved);
        rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
        rows.extend(run_problem(app, k, REMOVE));
    }
    if let Some(profiles) = app.state.pages.get(PROVIDERS).map(parse_provider_profiles) {
        rows.push(provider_profiles_panel(cx, app, k, &profiles));
    }
    forms::group(k, Section::Model.id(), Section::Model.title(), rows)
}

// ---- Notifications ----

const NOTIFICATION_LEVELS: [(&str, &str); 3] = [
    ("approvals_only", "Approvals and problems"),
    ("briefs_and_approvals", "Everything"),
    ("silent", "Silent"),
];

/// Of which finished turns the person is told.
const NOTIFY_DONE_OF: [(&str, &str); 3] = [
    ("long", "Longer than a minute"),
    ("always", "All"),
    ("never", "None"),
];

/// Local 08:00 on the calendar day after `now_ms`, computed deterministically from `zone`.
pub fn until_tomorrow_ms(zone: Zone, now_ms: i64) -> u64 {
    let today_midnight = zone.midnight(now_ms);
    let tomorrow_midnight = zone.midnight(today_midnight + 26 * 3_600_000);
    u64::try_from(tomorrow_midnight + 8 * 3_600_000).unwrap_or(0)
}

fn edit_quiet_field(app: &mut App, key: &str, new: &str) {
    app.state.pages.saves.edit(NOTIFY_QUIET);
    app.forms.set(key, new);
}

fn save_quiet(app: &mut App) {
    let Some(policy) = app.state.pages.value::<NotificationPolicy>(NOTIFICATIONS) else {
        return;
    };
    let start = app
        .forms
        .value(QUIET_START, &policy.quiet_start)
        .trim()
        .to_owned();
    let end = app
        .forms
        .value(QUIET_END, &policy.quiet_end)
        .trim()
        .to_owned();
    app.forms.send(&[QUIET_START, QUIET_END]);
    app.run(
        NOTIFY_QUIET,
        "set_notifications",
        json!({"quietStart": start, "quietEnd": end}),
        &[NOTIFICATIONS, notify::POLICY],
    );
}

fn notifications(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, NOTIFICATIONS));
    rows.extend(load_problem(app, k, NOTIFICATIONS));
    if let Some(policy) = app.state.pages.value::<NotificationPolicy>(NOTIFICATIONS) {
        let level_select = forms::row_select(
            app,
            cx,
            "settings-notify-level",
            "Level",
            &NOTIFICATION_LEVELS,
            &policy.level,
            |app, next| {
                app.run(
                    NOTIFY_LEVEL,
                    "set_notifications",
                    json!({"level": next}),
                    &[NOTIFICATIONS, notify::POLICY],
                );
            },
        )
        .min_w(CONTROL_W);
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Level",
                Some(
                    "When Bate alerts you while the window is not in front. A problem is a routine that failed or did not run. Everything adds what a routine wrote, on your phone.",
                ),
                controls_of(app, k, NOTIFY_LEVEL, vec![level_select]),
            ),
            NOTIFY_LEVEL,
        ));

        let done_select = forms::row_select(
            app,
            cx,
            "settings-notify-done",
            "Finished turns",
            &NOTIFY_DONE_OF,
            &policy.done,
            |app, next| {
                app.run(
                    NOTIFY_DONE,
                    "set_notifications",
                    json!({"done": next}),
                    &[NOTIFICATIONS, notify::POLICY],
                );
            },
        )
        .min_w(CONTROL_W);
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Finished turns",
                Some(
                    "Tells you when a bot is done with what you asked, and lets you reply from the notification. Not while the level is Silent.",
                ),
                controls_of(app, k, NOTIFY_DONE, vec![done_select]),
            ),
            NOTIFY_DONE,
        ));

        let start_field = forms::field(
            app,
            k,
            QUIET_START,
            "Quiet hours start",
            &policy.quiet_start,
        )
        .placeholder("22:00")
        .on_change(|app: &mut App, _, new| edit_quiet_field(app, QUIET_START, new))
        .on_submit(|app: &mut App, _| save_quiet(app))
        .build(cx)
        .pad_xy(SPACE_3 - CARET_ROOM, 0.0)
        .w(CONTROL_W_SHORT);
        let end_field = forms::field(app, k, QUIET_END, "Quiet hours end", &policy.quiet_end)
            .placeholder("08:00")
            .on_change(|app: &mut App, _, new| edit_quiet_field(app, QUIET_END, new))
            .on_submit(|app: &mut App, _| save_quiet(app))
            .build(cx)
            .pad_xy(SPACE_3 - CARET_ROOM, 0.0)
            .w(CONTROL_W_SHORT);
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Quiet hours start",
                Some(
                    "Local 24-hour HH:MM (empty turns quiet hours off). What still waits is told when they end.",
                ),
                start_field,
            ),
            NOTIFY_QUIET,
        ));
        rows.push(forms::setting(
            k,
            "Quiet hours end",
            Some("Local 24-hour HH:MM."),
            end_field,
        ));

        let mut quiet_buttons = vec![
            forms::action(
                k,
                "settings-notify-quiet-save",
                "Save",
                Kind::Primary,
                false,
                app.forms.value(QUIET_START, &policy.quiet_start).trim() != policy.quiet_start
                    || app.forms.value(QUIET_END, &policy.quiet_end).trim() != policy.quiet_end,
            )
            .on_press(|app: &mut App| save_quiet(app)),
        ];
        let has_quiet = !policy.quiet_start.is_empty()
            || !policy.quiet_end.is_empty()
            || !app.forms.value(QUIET_START, &policy.quiet_start).is_empty()
            || !app.forms.value(QUIET_END, &policy.quiet_end).is_empty();
        if has_quiet {
            quiet_buttons.push(
                forms::action(
                    k,
                    "settings-notify-quiet-clear",
                    "Clear",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(|app: &mut App| {
                    app.forms.send(&[QUIET_START, QUIET_END]);
                    app.run(
                        NOTIFY_QUIET,
                        "set_notifications",
                        json!({"quietStart": "", "quietEnd": ""}),
                        &[NOTIFICATIONS, notify::POLICY],
                    );
                }),
            );
        }
        quiet_buttons.extend(forms::saved(app, k, NOTIFY_QUIET));
        rows.push(forms::actions(quiet_buttons).pad_xy(0.0, SPACE_2));

        let now = app.now_ms();
        let now_u64 = u64::try_from(now.max(0)).unwrap_or(0);
        let snoozed = policy.snooze_until_ms > now_u64;
        let snooze_hint = if snoozed {
            format!(
                "Snoozed until {}.",
                times::day_time(&app.zone, policy.snooze_until_ms as i64, now)
            )
        } else {
            "Hold all notifications for a while. What still waits is told after.".to_owned()
        };
        let one_hour = small(k, "settings-notify-snooze-1h", "1 hour", Kind::Fill, true).on_press(
            |app: &mut App| {
                let until = u64::try_from(app.now_ms().max(0))
                    .unwrap_or(0)
                    .saturating_add(3_600_000);
                app.run(
                    NOTIFY_SNOOZE,
                    "set_notifications",
                    json!({"snoozeUntilMs": until}),
                    &[NOTIFICATIONS, notify::POLICY],
                );
            },
        );
        let until_tomorrow = small(
            k,
            "settings-notify-snooze-tomorrow",
            "Until tomorrow",
            Kind::Fill,
            true,
        )
        .on_press(|app: &mut App| {
            let until = until_tomorrow_ms(app.zone, app.now_ms());
            app.run(
                NOTIFY_SNOOZE,
                "set_notifications",
                json!({"snoozeUntilMs": until}),
                &[NOTIFICATIONS, notify::POLICY],
            );
        });
        let clear_snooze = small(
            k,
            "settings-notify-snooze-clear",
            "Clear",
            Kind::Fill,
            snoozed,
        )
        .on_press(|app: &mut App| {
            app.run(
                NOTIFY_SNOOZE,
                "set_notifications",
                json!({"snoozeUntilMs": 0}),
                &[NOTIFICATIONS, notify::POLICY],
            );
        });
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Snooze",
                Some(&snooze_hint),
                controls_of(
                    app,
                    k,
                    NOTIFY_SNOOZE,
                    vec![one_hour, until_tomorrow, clear_snooze],
                ),
            ),
            NOTIFY_SNOOZE,
        ));
    }
    // The page's title is the name of its one section.
    forms::card(k, Section::Notifications.id(), rows)
}

// ---- Bug report ----

fn report(app: &App, k: &Tokens) -> V {
    let mut rows = vec![forms::setting(
        k,
        "Logs and a summary of the settings",
        Some("Conversations are not included."),
        small(
            k,
            "settings-report",
            "Export a bug report",
            Kind::Fill,
            true,
        )
        .on_press(|app: &mut App| app.run(REPORT, "export_report", json!({}), &[])),
    )];
    if let Some(path) = app
        .state
        .pages
        .saves
        .output(REPORT)
        .and_then(|out| out["path"].as_str())
        .filter(|path| !path.is_empty())
    {
        rows.push(
            spans(
                k,
                &[(false, "Saved to "), (true, path)],
                SIZE_UI,
                LEADING,
                k.fg,
            )
            .pad_xy(0.0, SPACE_2),
        );
    }
    rows.extend(run_problem(app, k, REPORT));
    forms::group(k, Section::Report.id(), Section::Report.title(), rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_provider_profiles_ignores_secret_keys_and_malformed_rows() {
        assert!(parse_provider_profiles(&json!({})).is_empty());
        assert!(parse_provider_profiles(&json!({"providers": []})).is_empty());
        assert!(parse_provider_profiles(&json!({"providers": "bad"})).is_empty());

        let payload = json!({
            "providers": [
                {
                    "id": "local",
                    "name": "Local server",
                    "url": "http://127.0.0.1:1234/v1",
                    "defaultModel": "model-one",
                    "hasKey": true,
                    "apiKey": "sk-must-never-be-kept",
                    "key": "sk-raw-secret"
                },
                {
                    "id": "staging",
                    "name": "Staging server",
                    "url": "https://models.example.net/v1",
                    "default_model": "",
                    "has_key": false,
                    "secret": "top-secret-value"
                },
                {"id": "", "name": "Empty id"},
                {"name": "Missing id"},
                null
            ]
        });

        let profiles = parse_provider_profiles(&payload);
        assert_eq!(
            profiles,
            vec![
                ProviderProfile {
                    id: "local".to_owned(),
                    name: "Local server".to_owned(),
                    url: "http://127.0.0.1:1234/v1".to_owned(),
                    default_model: Some("model-one".to_owned()),
                    picture_model: None,
                    has_key: true,
                },
                ProviderProfile {
                    id: "staging".to_owned(),
                    name: "Staging server".to_owned(),
                    url: "https://models.example.net/v1".to_owned(),
                    default_model: None,
                    picture_model: None,
                    has_key: false,
                },
            ]
        );
        let debug = format!("{profiles:?}");
        assert!(!debug.contains("sk-must-never-be-kept"));
        assert!(!debug.contains("sk-raw-secret"));
        assert!(!debug.contains("top-secret-value"));
    }
}
