//! The app's Settings: Appearance, ChatGPT, Model server, Other devices, Bate Helper, Quick Ask,
//! Updates and Bug report (`AppSettings.tsx`), every section in one scroll beside a list of them
//! that jumps to each. The window is the shell, so the sections that only the shell has are here.
//!
//! Each read is a [`Resource`] under a key that starts `settings:`, asked when the screen is shown
//! and again when the service says it changed; each change is a `run` under `settings:run:<what>`
//! whose "Saved" or error shows by its control. What is typed lives in `App::forms`. The sections
//! with more in them are in `settings_*`.

use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::settings_devices as devices;
use crate::settings_helper as helper;
use crate::settings_quick as quick;
use crate::settings_updates as updates;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use weft::{Act, Align, Cx, Edges, El, Justify, Role, SchemeChoice, Shadow, col, rich, row, span};

type V = El<App>;

/// How often the other devices are looked for again while Settings is shown (the page's 2 s).
pub const POLL: Duration = Duration::from_secs(2);

/// The scroller that holds every section.
pub const PAGE: &str = "settings-page";

pub const CHATGPT: &str = "settings:chatgpt";
pub const KEYCHAIN: &str = "settings:keychain";
pub const PROVIDER: &str = "settings:provider";
pub const PROVIDERS: &str = "settings:providers";
pub const LAN: &str = "settings:lan";
pub const HELPER: &str = "settings:helper";
pub const QUICK: &str = "settings:quick";
pub const UPDATE: &str = "settings:update";

/// The key a change is run under, where its "Saved" and its error are kept: `settings:run:<what>`.
pub fn run_key(what: &str) -> String {
    format!("settings:run:{what}")
}

const URL: &str = "settings:url";
const KEY: &str = "settings:key";
const SAVE: &str = "settings:run:save";
const REMOVE: &str = "settings:run:remove";
const LOOK: &str = "settings:run:look";
const SIGN: &str = "settings:run:chatgpt";
const REPORT: &str = "settings:run:report";

/// A section of Settings, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Appearance,
    ChatGpt,
    Model,
    Devices,
    Helper,
    Quick,
    Updates,
    Report,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Appearance,
        Section::ChatGpt,
        Section::Model,
        Section::Devices,
        Section::Helper,
        Section::Quick,
        Section::Updates,
        Section::Report,
    ];

    /// What the group is keyed by (`group-<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::ChatGpt => "chatgpt",
            Section::Model => "model",
            Section::Devices => "devices",
            Section::Helper => "helper",
            Section::Quick => "quick",
            Section::Updates => "updates",
            Section::Report => "report",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::ChatGpt => "ChatGPT",
            Section::Model => "Model server",
            Section::Devices => "Other devices",
            Section::Helper => "Bate Helper",
            Section::Quick => "Quick Ask",
            Section::Updates => "Updates",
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

/// What this screen holds besides what `App::forms` and `State::pages` keep.
#[derive(Debug)]
pub struct Page {
    /// The section the list marks.
    pub current: Section,
    /// The colours the person chose. The window keeps no settings of its own yet, so the choice
    /// lasts until the window is closed.
    pub look: Look,
    /// The Shortcut button waits for the next chord.
    pub recording: bool,
    /// Counts the times the network was opened or closed: a pairing code of before is not shown.
    pub pairing: u32,
    /// How often the other devices are asked again while the screen is shown; none for a window
    /// that is not a person's (a picture, a test).
    every: Option<Duration>,
    /// A wait for the next look is on its way.
    ticking: bool,
}

impl Default for Page {
    fn default() -> Page {
        Page {
            current: Section::Appearance,
            look: Look::System,
            recording: false,
            pairing: 0,
            every: None,
            ticking: false,
        }
    }
}

impl Page {
    /// The other devices are looked for again every `every` while Settings is shown.
    pub fn poll_every(&mut self, every: Duration) {
        self.every = Some(every);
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
    app.settings.current = Section::Appearance;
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
    watch(app, UPDATE, "get_update", &["update_changed"]);
    schedule(app);
    Vec::new()
}

/// Settings is opened at `section`, from the palette or a link: the list marks it and the scroller
/// goes to it.
pub fn open_at(app: &mut App, act: &mut Act, section: Section) {
    app.go(Screen::Settings);
    app.settings.current = section;
    jump(act, section);
}

/// The scroller goes to the group of `section`, its heading at the top of the page, or as high as
/// the page lets it. The scroller only moves as little as it takes to bring something into view,
/// and something taller than the view in by its start: so it goes to the end first (to a box that
/// is far below everything), then to the anchor of the group, a box as tall as the window that
/// starts at the group, which comes in by its start unless it is in view, as it is at the end only
/// when the page cannot go further.
fn jump(act: &mut Act, section: Section) {
    act.scroll_into_view(END);
    act.scroll_into_view(format!("anchor-{}", section.id()));
}

/// Where the end of the page is, for `jump`.
const END: &str = "anchor-end";

/// `group` with its anchor: a box as tall as the window, out of the flow, that starts `--space-2`
/// above the group, where the first group is in the page. The last group has the end's too.
fn anchored(cx: &Cx, section: Section, group: V) -> V {
    let height = cx.size().1;
    let mut wrap = col().child(
        weft::el()
            .key(format!("anchor-{}", section.id()))
            .absolute()
            .left(0.0)
            .top(-SPACE_2)
            .size(1.0, height),
    );
    if section == Section::Report {
        wrap = wrap.child(
            weft::el()
                .key(END)
                .absolute()
                .left(0.0)
                .top(height * 100.0)
                .size(1.0, height),
        );
    }
    wrap.child(group)
}

/// The other devices are asked for again (they pair from their side). It does nothing unless
/// Settings is shown.
pub fn poll(app: &mut App) {
    if app.screen == Screen::Settings {
        app.watch(lan_resource());
    }
}

/// The next look is awaited on a thread that wakes the window through its proxy, and only while
/// the screen is shown: a window that is somewhere else is not woken.
fn schedule(app: &mut App) {
    let Some(every) = app.settings.every else {
        return;
    };
    if app.settings.ticking {
        return;
    }
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    app.settings.ticking = true;
    std::thread::spawn(move || {
        std::thread::sleep(every);
        proxy.send(|app: &mut App, _| tick(app));
    });
}

fn tick(app: &mut App) {
    app.settings.ticking = false;
    if app.screen == Screen::Settings {
        poll(app);
        schedule(app);
    }
}

/// What the service said is in: a model server that was saved shows as the service has it, and
/// the key that was typed is not kept.
pub fn after_lines(app: &mut App) {
    if app.screen != Screen::Settings {
        return;
    }
    let saves = &app.state.pages.saves;
    if saves.saved(SAVE) || saves.saved(REMOVE) {
        app.forms.forget(URL);
        app.forms.forget(KEY);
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
fn under_row(k: &Tokens, why: &str) -> V {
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
    row()
        .min_h(ROW_H)
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_4)
        .align(Align::Center)
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .child(words(what, SIZE_UI, LEADING, k.fg))
                .child(hint),
        )
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .shrink(0.0)
                .child(control),
        )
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

/// What is under the header ("Settings", drawn by the sheet): the list of sections, which stays
/// in sight, and every section in one scroll.
pub fn screen(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut sections = vec![
        anchored(cx, Section::Appearance, appearance(app, cx, k)),
        anchored(cx, Section::ChatGpt, chatgpt(app, k)),
        anchored(cx, Section::Model, model(app, k)),
    ];
    let mut devices = devices::groups(app, k).into_iter();
    let first = devices.next().expect("the devices group");
    let mut together = col().child(anchored(cx, Section::Devices, first));
    // The paired devices follow the group, `--space-5` below it, as any group does.
    for more in devices {
        together = together.gap(SPACE_5).child(more);
    }
    sections.push(together);
    sections.push(anchored(cx, Section::Helper, helper::group(app, k)));
    sections.push(anchored(cx, Section::Quick, quick::group(app, cx, k)));
    sections.push(anchored(cx, Section::Updates, updates::group(app, k)));
    sections.push(anchored(cx, Section::Report, report(app, k)));
    // The list starts `--space-2` left of the content, so that the words of its rows start at its
    // edge; the content starts `--space-2` lower, which is the page's own offset.
    row()
        .key("settings")
        .grow(1.0)
        .h(0.0)
        .pad_edges(Edges {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: SPACE_5 - SPACE_2,
        })
        .gap(SPACE_5)
        .child(nav(app, k))
        .child(
            col()
                .key(PAGE)
                .grow(1.0)
                .w(0.0)
                .h_full()
                .scroll_y()
                .pad_edges(Edges {
                    top: SPACE_2,
                    right: SPACE_5,
                    bottom: SPACE_5,
                    left: 0.0,
                })
                .child(col().w_full().max_w(THREAD_W).child(forms::stack(sections))),
        )
}

/// `.settings nav`: a button for each section, the one shown marked.
fn nav(app: &App, k: &Tokens) -> V {
    let mut list = col()
        .key("settings-nav")
        .role(Role::Group)
        .label("Settings sections")
        .w(NAV_W + SPACE_2)
        .shrink(0.0)
        .gap(SPACE_0);
    for section in Section::ALL {
        let current = section == app.settings.current;
        list = list.child(
            controls::button(
                k,
                format!("settings-nav-{}", section.id()),
                section.title(),
                false,
            )
            .checked(current)
            .w_full()
            .min_h(CONTROL_H)
            .pad_xy(SPACE_2, 0.0)
            .gap(SPACE_2)
            .justify(Justify::Start)
            .fill(if current {
                k.bg_current
            } else {
                weft::Color::TRANSPARENT
            })
            .hover_fill(k.bg_hover)
            .on_press_with(move |app: &mut App, act| {
                app.settings.current = section;
                jump(act, section);
            })
            .child(words(section.title(), SIZE_UI, LEADING, k.fg).weight(400)),
        );
    }
    list
}

// ---- Appearance ----

fn appearance(app: &App, cx: &Cx, k: &Tokens) -> V {
    let choose = forms::row_select(
        app,
        cx,
        "settings-look",
        "Colours",
        &Look::ALL,
        app.settings.look.name(),
        |app, name| {
            let Some(look) = Look::of(name) else {
                return;
            };
            if app.settings.look == look {
                return;
            }
            app.settings.look = look;
            // The colours are the window's, set at its next turn (the select's choice has no
            // `Act` of its own).
            app.later(move |_, act| act.set_scheme(look.choice()));
            // Nothing is asked of the service: the colours are the window's own.
            app.state.pages.saves.done(LOOK, json!({}));
        },
    )
    .min_w(CONTROL_W);
    let row = forms::setting(
        k,
        "Colours",
        Some("Light or dark, or the same as macOS. Every Bate window changes at once."),
        controls_of(app, k, LOOK, vec![choose]),
    );
    forms::group(
        k,
        Section::Appearance.id(),
        Section::Appearance.title(),
        vec![with_error(app, k, row, LOOK)],
    )
}

// ---- ChatGPT ----

#[derive(Debug, Deserialize)]
struct Chatgpt {
    #[serde(rename = "signedIn")]
    signed_in: bool,
}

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
    match app
        .state
        .pages
        .value::<Chatgpt>(CHATGPT)
        .map(|c| c.signed_in)
    {
        Some(true) => rows.push(forms::setting(
            k,
            "Signed in",
            Some("Every bot runs on your ChatGPT plan, not on the model server."),
            small(k, "settings-sign-out", "Sign out", Kind::Fill, true).on_press(
                |app: &mut App| {
                    app.run(SIGN, "sign_out_chatgpt", json!({}), &[CHATGPT]);
                },
            ),
        )),
        Some(false) => {
            rows.push(forms::setting(
                k,
                "Not signed in",
                Some("Bots then run on your ChatGPT plan. The sign-in happens in your browser."),
                small(
                    k,
                    "settings-sign-in",
                    "Sign in with ChatGPT",
                    Kind::Primary,
                    true,
                )
                .on_press(|app: &mut App| {
                    app.sign_in(SIGN, "sign_in_chatgpt", json!({}));
                }),
            ));
        }
        None => {}
    }
    rows.extend(run_problem(app, k, &run_key("keychain")));
    rows.extend(run_problem(app, k, SIGN));
    forms::group(k, Section::ChatGpt.id(), Section::ChatGpt.title(), rows)
}

// ---- Model server ----

#[derive(Debug, Deserialize)]
struct Provider {
    url: Option<String>,
    #[serde(rename = "hasKey")]
    has_key: bool,
    #[serde(rename = "fromEnv")]
    from_env: bool,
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
                        has_key,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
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
                header = header.child(
                    controls::kit_cx(k.scheme, |cx| {
                        weft_kit::Badge::new("Key saved")
                            .tone(weft_kit::Tone::Neutral)
                            .build(cx)
                    })
                    .pad_xy(SPACE_2, 0.0)
                    .radius(RADIUS_S),
                );
            }
            let subtitle = match (&profile.default_model, profile.url.is_empty()) {
                (Some(model), false) => format!("{} · {model}", profile.url),
                (Some(model), true) => model.clone(),
                (None, _) => profile.url.clone(),
            };
            let mut card = col()
                .key(format!("settings-provider-profile-{}", profile.id))
                .pad_xy(SPACE_3, SPACE_2)
                .gap(SPACE_0)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
                .child(header);
            if !subtitle.is_empty() {
                card = card.child(words(subtitle, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
            }
            card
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
const CARET_ROOM: f32 = 2.0;

fn edit_model_field(app: &mut App, key: &str, new: &str) {
    app.state.pages.saves.edit(SAVE);
    app.state.pages.saves.edit(REMOVE);
    app.forms.set(key, new);
}

/// A text field whose edit takes the "Saved" of the change `saves` away. Its words start
/// `--space-3` in, as the stylesheet's `input` padding has them, which the caret's room is part of.
fn typed_field(app: &App, k: &Tokens, key: &'static str, label: &str, saved: &str) -> V {
    forms::field(app, k, key, label, saved)
        .pad_xy(SPACE_3 - CARET_ROOM, 0.0)
        .on_change(move |app: &mut App, _, new| edit_model_field(app, key, new))
        .w_full()
}

/// Saves the server and the key as typed: a key left empty keeps the saved one.
fn save(app: &mut App) {
    let Some(provider) = app.state.pages.value::<Provider>(PROVIDER) else {
        return;
    };
    let url = app
        .forms
        .value(URL, provider.url.as_deref().unwrap_or(""))
        .trim()
        .to_owned();
    let key = app.forms.value(KEY, "").trim().to_owned();
    app.run(
        SAVE,
        "set_provider",
        json!({"url": url, "key": key}),
        &[PROVIDER],
    );
}

fn model(app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, PROVIDER));
    rows.extend(load_problem(app, k, PROVIDER));
    if let Some(provider) = app.state.pages.value::<Provider>(PROVIDER) {
        let url = typed_field(app, k, URL, "URL", provider.url.as_deref().unwrap_or(""))
            .placeholder("http://127.0.0.1:1234/v1")
            .on_submit(|app: &mut App, _| save(app));
        let place = match (provider.has_key, provider.from_env) {
            (true, true) => "(key from the environment)",
            (true, false) => "(key saved; enter new to change)",
            _ => "optional",
        };
        let key = typed_field(app, k, KEY, "API key", "")
            .masked(true)
            .placeholder(place)
            .on_submit(|app: &mut App, _| save(app));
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
        let mut buttons = vec![
            forms::action(k, "settings-save", "Save", Kind::Primary, false, true)
                .on_press(|app: &mut App| save(app)),
        ];
        if provider.has_key && !provider.from_env {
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
                    app.run(
                        REMOVE,
                        "set_provider",
                        json!({"url": url, "key": Value::Null}),
                        &[PROVIDER],
                    );
                }),
            );
        }
        let saved = forms::saved(app, k, SAVE).or_else(|| forms::saved(app, k, REMOVE));
        buttons.extend(saved);
        rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
        rows.extend(run_problem(app, k, REMOVE));
    }
    if let Some(profiles) = app.state.pages.get(PROVIDERS).map(parse_provider_profiles)
        && let Some(section) = provider_profiles_section(k, &profiles)
    {
        rows.push(section);
    }
    forms::group(k, Section::Model.id(), Section::Model.title(), rows)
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
    use crate::bridge::Bridge;
    use crate::resource::Failure;
    use crate::zone::Zone;
    use std::path::PathBuf;
    use weft::Scheme;

    fn test_app() -> App {
        let mut app = App::new(
            Bridge::start(PathBuf::from("/nonexistent-bate-test.sock")),
            Zone::Fixed(0),
            Some(crate::app::picture_now()),
            None,
        );
        app.screen = Screen::Settings;
        app
    }

    #[test]
    fn editing_url_or_key_after_remove_clears_remove_saved_so_polls_keep_typed_input() {
        let mut app = test_app();
        app.state.pages.saves.done(REMOVE, json!({}));
        assert!(app.state.pages.saves.saved(REMOVE));

        app.forms.set(URL, "https://old.example/v1");
        app.forms.set(KEY, "sk-old");
        after_lines(&mut app);
        assert_eq!(app.forms.typed(URL), None);
        assert_eq!(app.forms.typed(KEY), None);

        edit_model_field(&mut app, URL, "https://new.example/v1");
        assert!(!app.state.pages.saves.saved(REMOVE));
        edit_model_field(&mut app, KEY, "sk-new");
        after_lines(&mut app);
        assert_eq!(app.forms.typed(URL), Some("https://new.example/v1"));
        assert_eq!(app.forms.typed(KEY), Some("sk-new"));
    }

    #[test]
    fn editing_key_after_remove_clears_remove_saved_so_polls_keep_typed_key() {
        let mut app = test_app();
        app.state.pages.saves.done(REMOVE, json!({}));
        edit_model_field(&mut app, KEY, "sk-fresh");
        assert!(!app.state.pages.saves.saved(REMOVE));
        after_lines(&mut app);
        assert_eq!(app.forms.typed(KEY), Some("sk-fresh"));
    }

    #[test]
    fn keychain_run_problem_renders_only_when_ask_keychain_failed() {
        let mut app = test_app();
        let k = Tokens::of(Scheme::Light);
        let key = run_key("keychain");
        assert!(run_problem(&app, &k, &key).is_none());
        app.state.pages.saves.failed(
            &key,
            Failure {
                message: "keychain locked".to_owned(),
                code: "keychain_refused".to_owned(),
            },
        );
        assert!(run_problem(&app, &k, &key).is_some());
    }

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
                    has_key: true,
                },
                ProviderProfile {
                    id: "staging".to_owned(),
                    name: "Staging server".to_owned(),
                    url: "https://models.example.net/v1".to_owned(),
                    default_model: None,
                    has_key: false,
                },
            ]
        );
        let debug = format!("{profiles:?}");
        assert!(!debug.contains("sk-must-never-be-kept"));
        assert!(!debug.contains("sk-raw-secret"));
        assert!(!debug.contains("top-secret-value"));
    }

    #[test]
    fn provider_profiles_section_is_none_when_empty_and_some_when_populated() {
        let k = Tokens::of(Scheme::Light);
        assert!(provider_profiles_section(&k, &[]).is_none());

        let profiles = vec![
            ProviderProfile {
                id: "local".to_owned(),
                name: "Local server".to_owned(),
                url: "http://127.0.0.1:1234/v1".to_owned(),
                default_model: Some("model-one".to_owned()),
                has_key: true,
            },
            ProviderProfile {
                id: "backup".to_owned(),
                name: "Backup server".to_owned(),
                url: "https://backup.example.net/v1".to_owned(),
                default_model: None,
                has_key: false,
            },
        ];
        assert!(provider_profiles_section(&k, &profiles).is_some());
        assert!(provider_profiles_section(&Tokens::of(Scheme::Dark), &profiles).is_some());
    }
}
