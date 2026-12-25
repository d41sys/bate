//! `Tokens`: what the bot used today and this month, and the limits that stop it (`usage.ts`,
//! `get_usage`, `set_token_limit`).

use crate::app::App;
use crate::bot_settings_rows::{Ctx, Hint, key, row_of, saved_by, thousands};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::El;

type V = El<App>;

/// Tokens used over a period, and how many of its requests the server said nothing of.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tally {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub unreported: u64,
}

/// What `get_usage` says: a limit that is `None` is not set; `stops` is which work it holds.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub day: Option<u64>,
    pub month: Option<u64>,
    pub stops: String,
    /// The most one piece of work handed to another bot may use.
    pub handover: Option<u64>,
}

impl Default for Limit {
    fn default() -> Limit {
        Limit {
            day: None,
            month: None,
            stops: "unattended".to_owned(),
            handover: None,
        }
    }
}

/// What the requests of a day cost, by published prices, and the limit on it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spend {
    pub today_cents: u64,
    /// The requests of today whose price is not known.
    pub unpriced: u64,
    pub daily_cap_cents: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub today: Tally,
    pub month: Tally,
    pub limit: Limit,
    pub spend: Spend,
}

/// What requests cost: an estimate in dollars, that nothing is charged for them, or that their
/// price is not known.
pub fn cost_text(cents: u64, unpriced: u64) -> String {
    match (cents, unpriced) {
        (0, 0) => "No charge per use".to_owned(),
        (0, _) => "Price not known".to_owned(),
        (_, 0) => format!("≈ ${}", dollars(cents)),
        _ => format!("≈ ${} or more", dollars(cents)),
    }
}

/// `200` as "2.00".
fn dollars(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// The cost of today for Settings, and what is to be known of it.
fn spent_text(usage: &Usage) -> (String, &'static str) {
    let (spend, today) = (&usage.spend, &usage.today);
    if today.input.saturating_add(today.output) == 0 && spend.unpriced == 0 {
        return ("Nothing yet".to_owned(), "");
    }
    let hint = match (spend.today_cents, spend.unpriced) {
        (0, 0) => "A plan, or a model on this Mac.",
        (_, 0) => "An estimate from the provider\u{2019}s published prices.",
        _ if today.unreported > 0 => {
            "Bate does not know what some requests cost, so the spend limit does not count them. Those the server gave no token count for are in no limit."
        }
        _ => {
            "Bate has no published price for some requests, so the spend limit does not count them. A limit in tokens does."
        }
    };
    (cost_text(spend.today_cents, spend.unpriced), hint)
}

/// "12,345 tokens": what a limit counts, input and output.
pub fn token_count(t: &Tally) -> String {
    let n = t.input.saturating_add(t.output);
    format!(
        "{} {}",
        thousands(n),
        if n == 1 { "token" } else { "tokens" }
    )
}

/// What a period shows: its count with what it is made of, or that it is not counted when the
/// server said nothing of every request.
pub fn used_text(t: &Tally) -> (String, String) {
    if t.unreported > 0 && t.input.saturating_add(t.output) == 0 {
        return (
            "Not counted".to_owned(),
            "The model server (or the agent) does not say what a request used.".to_owned(),
        );
    }
    let cache = if t.cached > 0 {
        format!(" ({} from the cache)", thousands(t.cached))
    } else {
        String::new()
    };
    let parts = format!(
        "Input {}{cache}, output {}.",
        thousands(t.input),
        thousands(t.output)
    );
    let missing = if t.unreported > 0 {
        format!(
            " {} {} not reported and {} not in it.",
            thousands(t.unreported),
            if t.unreported == 1 {
                "request was"
            } else {
                "requests were"
            },
            if t.unreported == 1 { "is" } else { "are" },
        )
    } else {
        String::new()
    };
    (token_count(t), parts + &missing)
}

/// A limit as typed: empty is none, else a number of 1 or more; `None` is not a limit.
fn limit_of(typed: &str) -> Option<Value> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(Value::Null);
    }
    typed
        .parse::<u64>()
        .ok()
        .filter(|n| *n >= 1)
        .map(|n| json!(n))
}

/// The largest spend limit the service takes, in cents.
const MAX_SPEND: u64 = 1_000_000;

/// A spend limit as typed, in cents: empty is none, else dollars with at most two decimals after
/// a point or a comma; `None` is not a limit.
fn cents_of(typed: &str) -> Option<Value> {
    let typed = typed.trim().trim_start_matches('$').trim_start();
    if typed.is_empty() {
        return Some(Value::Null);
    }
    let (whole, part) = typed.split_once(['.', ',']).unwrap_or((typed, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.len() > 9 || part.len() > 2 || !digits(whole) || !digits(part) {
        return None;
    }
    let number = |s: &str| s.parse::<u64>().unwrap_or(0);
    let cents = number(whole) * 100 + number(&format!("{part:0<2}"));
    (1..=MAX_SPEND).contains(&cents).then(|| json!(cents))
}

/// The spend limit as its box shows it.
fn saved_spend(usage: &Usage) -> String {
    usage.spend.daily_cap_cents.map(dollars).unwrap_or_default()
}

/// The fields of `set_token_limit` from what the boxes hold.
fn fields(app: &App, id: &str, usage: &Usage) -> Option<Value> {
    let saved_day = usage.limit.day.map(|n| n.to_string()).unwrap_or_default();
    let saved_month = usage.limit.month.map(|n| n.to_string()).unwrap_or_default();
    let saved_handover = usage
        .limit
        .handover
        .map(|n| n.to_string())
        .unwrap_or_default();
    let typed = |name: &str, saved: &str| app.forms.value(&key(id, name), saved).to_owned();
    Some(json!({
        "bot": id,
        "day": limit_of(&typed("limit-day", &saved_day))?,
        "month": limit_of(&typed("limit-month", &saved_month))?,
        "stops": typed("limit-stops", &usage.limit.stops),
        "handover": limit_of(&typed("limit-handover", &saved_handover))?,
        "dailySpendCents": cents_of(&typed("limit-spend", &saved_spend(usage)))?,
    }))
}

/// Save limits (or Enter in a box).
fn save(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let usage_key = key(&bot.id, "usage");
    let Some(usage) = app.state.pages.value::<Usage>(&usage_key) else {
        return;
    };
    if let Some(fields) = fields(app, &bot.id, &usage) {
        let limits = key(&bot.id, "limits");
        app.state.pages.saves.edit(&limits);
        app.run(&limits, "set_token_limit", fields, &[&usage_key]);
    }
}

pub fn tokens(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let mut rows: Vec<V> = Vec::new();
    if let Some(usage) = cx.app.state.pages.value::<Usage>(&cx.key("usage")) {
        for (name, what, tally) in [
            ("today", "Used today", &usage.today),
            ("month", "Used this month", &usage.month),
        ] {
            let (value, hint) = used_text(tally);
            rows.push(row_of(cx, what).hint(Hint::Plain(hint)).control(
                words(&value, SIZE_UI, LEADING, k.fg).key(cx.key(&format!("used-{name}"))),
            ));
        }
        let (value, hint) = spent_text(&usage);
        let mut cost = row_of(cx, "Cost today");
        if !hint.is_empty() {
            cost = cost.hint(hint);
        }
        rows.push(cost.control(words(&value, SIZE_UI, LEADING, k.fg).key(cx.key("used-cost"))));
        if cx.bot.agent.is_some() {
            rows.push(forms::note(
                k,
                "This bot runs on an installed agent: it is counted only if the agent says what it used, and a limit does not stop it.",
            ));
        }
        let saved_day = usage.limit.day.map(|n| n.to_string()).unwrap_or_default();
        let saved_month = usage.limit.month.map(|n| n.to_string()).unwrap_or_default();
        let day = forms::number(cx.app, k, &cx.key("limit-day"), "Limit per day", &saved_day)
            .placeholder("No limit")
            .on_submit(|app: &mut App, _| save(app))
            .build(cx.ui)
            .w(CONTROL_W_SHORT);
        let month = forms::number(
            cx.app,
            k,
            &cx.key("limit-month"),
            "Limit per month",
            &saved_month,
        )
        .placeholder("No limit")
        .on_submit(|app: &mut App, _| save(app))
        .build(cx.ui)
        .w(CONTROL_W_SHORT);
        let spend = forms::field(
            cx.app,
            k,
            &cx.key("limit-spend"),
            "Spend limit per day, in US dollars",
            &saved_spend(&usage),
        )
        .placeholder("No limit")
        .on_submit(|app: &mut App, _| save(app))
        .build(cx.ui)
        .w(CONTROL_W_SHORT);
        let id = cx.bot.id.clone();
        let stops = cx.select(
            "limit-stops",
            "The limits stop",
            &[
                ("unattended", "Unattended work"),
                ("everything", "Everything, your messages too"),
            ],
            cx.typed("limit-stops", &usage.limit.stops),
            move |app, value| {
                let name = key(&id, "limit-stops");
                app.state.pages.saves.edit(&key(&id, "limits"));
                app.forms.set(&name, value);
            },
        );
        rows.push(
            row_of(cx, "Limit per day")
                .hint("Input and output tokens, counted from midnight. Empty: no limit.")
                .control(day),
        );
        rows.push(
            row_of(cx, "Limit per month")
                .hint("Counted from the 1st. Empty: no limit.")
                .control(month),
        );
        rows.push(
            row_of(cx, "Spend limit per day")
                .hint("US dollars, by published prices, counted from midnight. Empty: no limit.")
                .control(spend),
        );
        rows.push(
            row_of(cx, "The limits stop")
                .hint("Unattended work is routines and messages from other bots and from channels. A turn that reaches a limit ends with the reason; a routine is skipped.")
                .control(stops),
        );
        let saved_handover = usage
            .limit
            .handover
            .map(|n| n.to_string())
            .unwrap_or_default();
        let handover = forms::number(
            cx.app,
            k,
            &cx.key("limit-handover"),
            "Limit per handover",
            &saved_handover,
        )
        .placeholder("No limit")
        .on_submit(|app: &mut App, _| save(app))
        .build(cx.ui)
        .w(CONTROL_W_SHORT);
        rows.push(
            row_of(cx, "Limit per handover")
                .hint("Tokens for each piece of work this bot hands to another, with what that bot hands on. It stops bots on Bate\u{2019}s own engine; an installed agent cannot be stopped part way. Empty: no limit.")
                .control(handover),
        );
        let valid = fields(cx.app, &cx.bot.id, &usage).is_some();
        let mut buttons = vec![
            forms::action(
                k,
                cx.key("save-limits"),
                "Save limits",
                Kind::Primary,
                false,
                valid,
            )
            .on_press(|app: &mut App| save(app)),
        ];
        buttons.extend(saved_by(cx, "limits"));
        buttons.extend(forms::failure(cx.app, k, &cx.key("limits")));
        rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
    }
    if let Some(message) = cx.app.state.pages.error(&cx.key("usage")) {
        rows.push(forms::error(k, message).pad_xy(0.0, SPACE_2));
    }
    forms::group(k, "tokens", "Tokens", rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_period_says_what_it_is_made_of_and_what_is_missing() {
        let tally = |input, cached, output, unreported| Tally {
            input,
            cached,
            output,
            unreported,
        };
        assert_eq!(
            used_text(&tally(12_000, 0, 345, 0)),
            (
                "12,345 tokens".to_owned(),
                "Input 12,000, output 345.".to_owned()
            )
        );
        assert_eq!(
            used_text(&tally(1, 0, 0, 0)).0,
            "1 token",
            "one is not tokens"
        );
        assert_eq!(
            used_text(&tally(1_000, 400, 20, 2)).1,
            "Input 1,000 (400 from the cache), output 20. 2 requests were not reported and are not in it."
        );
        assert_eq!(
            used_text(&tally(0, 0, 0, 1)).0,
            "Not counted",
            "nothing was said of any request"
        );
    }

    #[test]
    fn a_limit_is_none_or_a_number_of_one_or_more() {
        assert_eq!(limit_of(""), Some(Value::Null));
        assert_eq!(limit_of(" 50 "), Some(json!(50)));
        assert_eq!(limit_of("0"), None);
    }

    #[test]
    fn a_spend_limit_is_typed_in_dollars_with_a_point_or_a_comma() {
        for (typed, cents) in [
            ("", Some(Value::Null)),
            ("2", Some(json!(200))),
            ("2.5", Some(json!(250))),
            (" $2,05 ", Some(json!(205))),
            (".50", Some(json!(50))),
            ("10000", Some(json!(1_000_000))),
            ("10000.01", None),
            ("0", None),
            ("2.505", None),
            ("1.000.000", None),
            ("two", None),
            ("-1", None),
        ] {
            assert_eq!(cents_of(typed), cents, "{typed}");
        }
        let usage = Usage {
            spend: Spend {
                daily_cap_cents: Some(205),
                ..Spend::default()
            },
            ..Usage::default()
        };
        assert_eq!(saved_spend(&usage), "2.05");
        assert_eq!(cents_of(&saved_spend(&usage)), Some(json!(205)));
    }

    #[test]
    fn a_cost_is_an_estimate_no_charge_or_not_known() {
        assert_eq!(cost_text(0, 0), "No charge per use");
        assert_eq!(cost_text(0, 3), "Price not known");
        assert_eq!(cost_text(112, 0), "≈ $1.12");
        assert_eq!(cost_text(112, 1), "≈ $1.12 or more");
        let mut usage = Usage::default();
        assert_eq!(spent_text(&usage).0, "Nothing yet");
        usage.today.output = 5;
        assert_eq!(spent_text(&usage).0, "No charge per use");
        usage.spend.unpriced = 1;
        assert!(spent_text(&usage).1.ends_with("A limit in tokens does."));
        usage.today.unreported = 1;
        assert!(spent_text(&usage).1.ends_with("are in no limit."));
    }

    #[test]
    fn large_token_totals_saturate_instead_of_overflowing_or_wrapping_to_not_counted() {
        let tally = Tally {
            input: u64::MAX,
            cached: 0,
            output: 1,
            unreported: 1,
        };
        let (count, hint) = used_text(&tally);
        assert_ne!(count, "Not counted");
        assert_eq!(count, format!("{} tokens", thousands(u64::MAX)));
        assert_eq!(token_count(&tally), count);
        assert!(hint.contains("1 request was not reported"));
    }
}
