//! The page Usage: what all bots used and what it cost (`list_usage`), per day, by bot, by model
//! and by what started the work. Pressing a bot narrows the rest of the page to it.

use crate::app::{App, Screen};
use crate::bot_settings_usage::{Tally, cost_text, token_count};
use crate::controls::{self, words};
use crate::dots::Dotted;
use crate::forms::{self, Kind};
use crate::pages;
use crate::resource::Resource;
use crate::times;
use crate::tokens::*;
use crate::view::avatar;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::motion::Motion;
use weft::{Align, Cursor, Cx, El, Justify, Role, col, el, row};

type V = El<App>;

const LISTED: &str = "usage:list";

/// The stretches of days there are, and what they are called.
const SPANS: [(u64, &str); 3] = [(7, "7 days"), (30, "30 days"), (90, "90 days")];

/// The height of the largest day's bar.
const PLOT_H: f32 = 140.0;
/// How strong the days are while another is pointed at.
const BACK: f32 = 0.4;

#[derive(Debug)]
pub struct Page {
    /// Which of [`SPANS`].
    span: usize,
    /// The bot the page is narrowed to.
    bot: Option<String>,
    /// The day the pointer is on.
    over: Option<usize>,
}

impl Default for Page {
    fn default() -> Page {
        Page {
            span: 1,
            bot: None,
            over: None,
        }
    }
}

/// What requests used and cost.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct Sum {
    input: u64,
    output: u64,
    /// Millionths of a dollar, of the requests whose price is known.
    micros: u64,
    /// How many requests have no known price.
    unpriced: u64,
}

impl Sum {
    fn add(self, other: Sum) -> Sum {
        Sum {
            input: self.input + other.input,
            output: self.output + other.output,
            micros: self.micros + other.micros,
            unpriced: self.unpriced + other.unpriced,
        }
    }

    fn tokens(self) -> u64 {
        self.input.saturating_add(self.output)
    }

    fn is_empty(self) -> bool {
        self.tokens() == 0 && self.unpriced == 0
    }

    fn cost(self) -> String {
        match self.is_empty() {
            true => "Nothing".to_owned(),
            // Rounded up: what cost something is never shown as nothing.
            false => cost_text(self.micros.div_ceil(10_000), self.unpriced),
        }
    }

    fn used(self) -> String {
        match self.tokens() {
            // A server that says nothing of tokens.
            0 if self.unpriced > 0 => "Not counted".to_owned(),
            _ => token_count(&Tally {
                input: self.input,
                output: self.output,
                ..Tally::default()
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Day {
    at: i64,
    #[serde(flatten)]
    sum: Sum,
}

/// A bot, a model or what started the work.
#[derive(Debug, Deserialize)]
struct Part {
    #[serde(alias = "bot", alias = "model", alias = "start")]
    what: String,
    #[serde(flatten)]
    sum: Sum,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    days: Vec<Day>,
    bots: Vec<Part>,
    models: Vec<Part>,
    starts: Vec<Part>,
    month: Sum,
    last_month: Sum,
    last_month_by_now: Sum,
}

fn resource(page: &Page) -> Resource {
    let fields = json!({"days": SPANS[page.span].0, "bot": page.bot});
    Resource::new(LISTED, "list_usage", fields, &["bots_changed"])
}

/// The screen is shown: it asks for what it shows, of every bot.
pub fn enter(app: &mut App) -> Vec<String> {
    app.usage.bot = None;
    app.usage.over = None;
    app.state.watch(resource(&app.usage))
}

fn ask(app: &mut App) {
    app.usage.over = None;
    app.watch(resource(&app.usage));
}

/// Narrows the page to `bot`, or shows every bot again.
fn narrow_to(app: &mut App, bot: Option<String>) {
    if app.usage.bot != bot {
        app.usage.bot = bot;
        ask(app);
    }
}

/// A bot that was deleted narrows the page no more. Run after every line taken in.
pub fn after_lines(app: &mut App) {
    let gone = (app.usage.bot.as_ref())
        .is_some_and(|id| app.state.listed && app.state.bots.iter().all(|bot| bot.id != *id));
    if gone && app.screen == Screen::Usage {
        narrow_to(app, None);
    }
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let spans =
        weft_kit::Segmented::new("usage-span", "How many days", SPANS.map(|(_, name)| name))
            .selected(Some(app.usage.span))
            .on_select(|app: &mut App, _, at| {
                app.usage.span = at;
                ask(app);
            });
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Usage"),
        pages::line(k, "What your bots used, and what it cost."),
        vec![controls::segments(k, spans)],
        None,
    );
    col().grow(1.0).h(0.0).child(header).child(forms::page(
        "usage-page",
        THREAD_W,
        body(app, k).pad_xy(0.0, SPACE_2),
    ))
}

fn body(app: &App, k: &Tokens) -> V {
    let page = col().gap(SPACE_5);
    let failed = app.state.pages.error(LISTED);
    // After a failure what came before may be of other days, or of another bot.
    let listed = app.state.pages.value::<Listed>(LISTED);
    let Some(listed) = listed.filter(|_| failed.is_none()) else {
        let retry = failed.map(|_| {
            row().child(
                forms::action(k, "usage-retry", "Try again", Kind::Fill, true, true).on_press(ask),
            )
        });
        return page
            .children(match failed {
                Some(why) => Some(forms::error(k, why)),
                None => forms::loading(app, k, LISTED),
            })
            .children(retry);
    };
    let one =
        (app.usage.bot.as_ref()).and_then(|id| app.state.bots.iter().find(|bot| bot.id == *id));
    let total = (listed.days.iter()).fold(Sum::default(), |all, day| all.add(day.sum));
    let whose = one.map(|bot| {
        let id = bot.id.clone();
        row()
            .key("usage-one")
            .gap(SPACE_2)
            .align(Align::Center)
            .child(avatar(bot, AVATAR, k))
            .child(
                words(format!("Only {}", bot.name), SIZE_UI, LEADING, k.fg)
                    .w(0.0)
                    .grow(1.0),
            )
            .child(
                forms::action(k, "usage-limits", "Limits", Kind::Ghost, true, true)
                    .label(format!("Limits of {}", bot.name))
                    .on_press(move |app: &mut App| {
                        app.open(&id);
                        app.go(Screen::BotSettings);
                    }),
            )
            .child(
                forms::action(k, "usage-all", "All bots", Kind::Fill, true, true)
                    .on_press(|app: &mut App| narrow_to(app, None)),
            )
    });
    let page = page.children(whose);
    if total.is_empty() {
        return page
            .child(controls::empty(
                k,
                "usage-empty",
                Dotted::Note,
                "Nothing was used in these days.",
            ))
            .children((!listed.bots.is_empty()).then(|| by_bot(app, k, &listed)));
    }
    let named = |id: &str, title: &str, parts: &[Part], name: fn(&str) -> String| {
        let rows = (parts.iter())
            .enumerate()
            .map(|(i, part)| {
                let line = part_line(k, None, &name(&part.what), part.sum, longest(parts));
                line.key(format!("usage-{id}-{i}"))
            })
            .collect();
        forms::group(k, &format!("usage-{id}"), title, rows)
    };
    page.child(days(app, k, &listed, total))
        .child(by_bot(app, k, &listed))
        .child(named("models", "By model", &listed.models, str::to_owned))
        .child(named(
            "starts",
            "By what started the work",
            &listed.starts,
            start_name,
        ))
}

fn start_name(start: &str) -> String {
    match start {
        "chat" => "Chats",
        "routine" => "Routines",
        "channel" => "Messages from channels",
        "compact" => "Summing up long chats",
        "check" => "Checking work",
        other => other,
    }
    .to_owned()
}

/// The sum of the days, a bar for each of them, and this month beside the last.
fn days(app: &App, k: &Tokens, listed: &Listed, total: Sum) -> V {
    let days = &listed.days;
    let over = app.usage.over.and_then(|i| days.get(i));
    let shown = match over {
        Some(day) => (times::day(&app.zone, day.at, app.now), day.sum),
        None => (format!("Last {} days", days.len()), total),
    };
    let head = col()
        .child(
            words(shown.1.cost(), SIZE_DISPLAY, LEADING_DISPLAY, k.fg)
                .key("usage-total")
                .tabular_nums(),
        )
        .child(
            words(
                format!("{}, {}", shown.0, shown.1.used()),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            )
            .tabular_nums(),
        );
    let month = |name: &str, sum: Sum| {
        row()
            .gap(SPACE_3)
            .justify(Justify::SpaceBetween)
            .child(words(name, SIZE_SMALL, LEADING_SMALL, k.fg_muted))
            .child(words(sum.cost(), SIZE_SMALL, LEADING_SMALL, k.fg).tabular_nums())
    };
    let months = col()
        .key("usage-months")
        .child(month("This month", listed.month))
        .child(month("Last month by this day", listed.last_month_by_now))
        .child(month("All of last month", listed.last_month));
    let mut note =
        "An estimate from published prices. A plan and a model on this Mac charge nothing per use."
            .to_owned();
    if total.unpriced > 0 {
        let many = crate::addons::counted(total.unpriced as usize, "request has", "requests have");
        note = format!("{many} no known price, and no part in the sum. {note}");
    }
    forms::tile(
        k,
        vec![
            weft::wrap_row()
                .gap(SPACE_4)
                .justify(Justify::SpaceBetween)
                .child(head)
                .child(months),
            bars(app, k, days),
            forms::note(k, &note).pad_xy(0.0, 0.0),
        ],
    )
    .key("usage-days")
}

/// A bar for each day, as high as what it cost; as what it used when nothing has a price.
fn bars(app: &App, k: &Tokens, days: &[Day]) -> V {
    let priced = days.iter().any(|day| day.sum.micros > 0);
    let size = |sum: Sum| if priced { sum.micros } else { sum.tokens() };
    let most = days.iter().map(|day| size(day.sum)).max().unwrap_or(0);
    let (gap, radius) = match days.len() {
        0..=7 => (SPACE_3, RADIUS_M),
        8..=31 => (SPACE_1, RADIUS_S),
        _ => (1.0, 1.5),
    };
    let day_name = |day: &Day| times::day(&app.zone, day.at, app.now);
    let bar = |(i, day): (usize, &Day)| {
        let share = size(day.sum) as f32 / most.max(1) as f32;
        let bar = el()
            .key(format!("usage-bar-{i}"))
            .w_full()
            .radius(radius)
            .animate(Motion::ease(FAST));
        let bar = if day.sum.is_empty() || share == 0.0 {
            bar.h(SPACE_0).fill(k.bg_soft_3)
        } else {
            bar.h((share * PLOT_H).max(SPACE_1))
                .linear_gradient(180.0, [(0.0, k.accent), (1.0, k.accent.with_alpha(0.45))])
                .opacity(match app.usage.over {
                    Some(over) if over != i => BACK,
                    _ => 1.0,
                })
        };
        // The whole height of the day answers the pointer.
        col()
            .key(format!("usage-day-{i}"))
            .role(Role::Image)
            .label(format!(
                "{}: {}, {}",
                day_name(day),
                day.sum.cost(),
                day.sum.used()
            ))
            .w(0.0)
            .grow(1.0)
            .h(PLOT_H)
            .justify(Justify::End)
            .on_hover(move |app: &mut App, on| {
                if on {
                    app.usage.over = Some(i);
                } else if app.usage.over == Some(i) {
                    app.usage.over = None;
                }
            })
            .child(bar)
    };
    let ends = [0, days.len() / 2, days.len().saturating_sub(1)];
    let names = ends.map(|i| {
        let name = days.get(i).map(day_name).unwrap_or_default();
        words(name, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
    });
    col()
        .key("usage-bars")
        .gap(SPACE_2)
        .child(
            row()
                .gap(gap)
                .align(Align::End)
                .children(days.iter().enumerate().map(bar)),
        )
        .child(row().justify(Justify::SpaceBetween).children(names))
}

fn longest(parts: &[Part]) -> Sum {
    (parts.iter()).fold(Sum::default(), |most, part| Sum {
        input: most.input.max(part.sum.tokens()),
        micros: most.micros.max(part.sum.micros),
        ..most
    })
}

/// A name, what it used and cost, and a line as long as its share beside the `longest`.
fn part_line(k: &Tokens, face: Option<V>, name: &str, sum: Sum, longest: Sum) -> V {
    let share = match longest.micros {
        0 => sum.tokens() as f32 / longest.tokens().max(1) as f32,
        most => sum.micros as f32 / most as f32,
    };
    let track = row()
        .w_full()
        .h(SPACE_1)
        .radius(SPACE_1 / 2.0)
        .fill(k.bg_soft_2)
        .child(
            el().h(SPACE_1)
                .w_frac(share.clamp(0.0, 1.0))
                .radius(SPACE_1 / 2.0)
                .animate(Motion::ease(FAST))
                .linear_gradient(90.0, [(0.0, k.accent.with_alpha(0.45)), (1.0, k.accent)]),
        );
    let said = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .children(face)
        .child(
            words(name, SIZE_UI, LEADING, k.fg)
                .max_lines(1)
                .tooltip_when_cut()
                .w(0.0)
                .grow(1.0),
        )
        .child(
            words(sum.used(), SIZE_SMALL, LEADING, k.fg_muted)
                .tabular_nums()
                .shrink(0.0),
        )
        .child(
            words(sum.cost(), SIZE_UI, LEADING, k.fg)
                .tabular_nums()
                .shrink(0.0),
        );
    col()
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_2)
        .child(said)
        .child(track)
}

/// Every bot, also while the page is narrowed to one; a press narrows it, and another lets go.
fn by_bot(app: &App, k: &Tokens, listed: &Listed) -> V {
    let longest = longest(&listed.bots);
    let rows = (listed.bots.iter())
        .map(|part| {
            let bot = app.state.bots.iter().find(|bot| bot.id == part.what);
            let name = bot.map_or(part.what.as_str(), |bot| bot.name.as_str());
            let chosen = app.usage.bot.as_ref() == Some(&part.what);
            let face = bot.map(|bot| avatar(bot, AVATAR, k));
            let line = part_line(k, face, name, part.sum, longest)
                .key(format!("usage-bot-{}", part.what))
                .role(Role::Button)
                .label(format!("{name}: {}, {}", part.sum.cost(), part.sum.used()))
                .selected(chosen)
                .pad_xy(SPACE_2, SPACE_2)
                .radius(RADIUS_L - SPACE_2)
                .hover_fill(k.bg_hover)
                .animate(Motion::ease(FAST))
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent);
            let line = if chosen {
                line.fill(k.bg_current)
            } else {
                line
            };
            let to = (!chosen).then(|| part.what.clone());
            line.on_press(move |app: &mut App| narrow_to(app, to.clone()))
        })
        .collect::<Vec<_>>();
    forms::section(
        k,
        "usage-bots",
        "By bot",
        // The rows' own corners and room are inside the card's.
        col()
            .pad(SPACE_2)
            .radius(RADIUS_L)
            .fill(k.bg_card)
            .hover_group()
            .children(rows),
    )
}

/// What the made-up service says, for pictures and tests.
pub fn made_up(request: &Value, now: i64) -> Value {
    let days = request["days"].as_u64().unwrap_or(7) as i64;
    let only = request["bot"].as_str();
    const DAY: i64 = 86_400_000;
    let sum = |micros: u64, unpriced: u64| {
        json!({"input": micros / 4, "cached": 0, "output": micros / 40, "micros": micros,
            "unpriced": unpriced})
    };
    let named = |name: &str, what: Value, mut of: Value| {
        of[name] = what;
        of
    };
    let bots = [("b1", 7_u64, 0), ("b2", 4, 0), ("b3", 1, 12)];
    let part: u64 = match only {
        None => 12,
        Some(id) => bots.iter().find(|(bot, ..)| *bot == id).map_or(0, |b| b.1),
    };
    let today = now - now.rem_euclid(DAY);
    let of_day = |i: i64| -> u64 {
        // Two days off in seven.
        let weight = [9_u64, 14, 6, 11, 17, 0, 2][(i % 7) as usize] + (i as u64 * 5) % 4;
        match i % 7 {
            5 => 0,
            _ => weight * 1_200 * part,
        }
    };
    let all: u64 = (0..days).map(of_day).sum();
    let each = all.checked_div(part).unwrap_or(0);
    json!({
        "days": (0..days).rev()
            .map(|i| named("at", json!(today - i * DAY), sum(of_day(i), 0)))
            .collect::<Vec<_>>(),
        "bots": bots.map(|(id, share, unpriced)| named("bot", json!(id), sum(each * share, unpriced))),
        "models": [
            named("model", json!("claude-opus-5-6"), sum(each * part * 3 / 4, 0)),
            named("model", json!("claude-sonnet-5-6"), sum(each * part / 4, 0)),
            named("model", json!("model-one"),
                json!({"input": 81_200, "cached": 0, "output": 4_100, "micros": 0, "unpriced": 12})),
        ],
        "starts": [
            named("start", json!("chat"), sum(each * part / 2, 12)),
            named("start", json!("routine"), sum(each * part * 3 / 8, 0)),
            named("start", json!("compact"), sum(each * part / 8, 0)),
        ],
        "month": sum(2_100_000 * part, 0),
        "lastMonth": sum(4_000_000 * part, 0),
        "lastMonthByNow": sum(1_800_000 * part, 0),
    })
}
