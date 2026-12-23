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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub today: Tally,
    pub month: Tally,
    pub limit: Limit,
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
        let id = cx.bot.id.clone();
        let stops = cx.select(
            "limit-stops",
            "The limit stops",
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
            row_of(cx, "The limit stops")
                .hint("Unattended work is routines and messages from other bots and from channels. A turn that reaches the limit ends with the reason; a routine is skipped.")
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
