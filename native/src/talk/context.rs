//! Read-only context window inspector popover (`context_report`).
//!
//! Shows aggregate token usage across system instructions, memory, skills, connectors, history,
//! and tool outputs, plus the input budget and compaction threshold, styled strictly with Zinc
//! tokens.

use crate::app::App;
use crate::controls::{self, words};
use crate::icons::{Glyph, sign};
use crate::state::ContextReport;
use crate::tokens::*;
use weft::{Align, Cross, El, Justify, Placement, Role, Side, col, el, overlay, row, text};

type V = El<App>;

/// The popover's width: a popover and room at its two edges.
const PANEL_W: f32 = POPOVER_W + SPACE_6;
/// The height of the bar of the budget.
const METER_H: f32 = SPACE_1 + SPACE_0;

/// Key of the Context Inspector popover.
pub const POPOVER: &str = "context-popover";
/// Key of the fallback compact context button shown when no meter fullness has arrived yet.
pub const BUTTON: &str = "context-button";
/// Key of the Refresh button inside the Context Inspector popover.
pub const REFRESH: &str = "context-refresh";

/// Human-readable name for a `context_report` segment kind.
pub fn segment_label(kind: &str) -> String {
    match kind {
        "instructions" | "system" => "System instructions".to_owned(),
        "memory" => "Memory".to_owned(),
        "skills" => "Skills".to_owned(),
        "connectors" => "Connectors".to_owned(),
        "history" => "History".to_owned(),
        "tool_outputs" => "Tool outputs".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => {
                    format!(
                        "{}{}",
                        first.to_uppercase(),
                        chars.as_str().replace('_', " ")
                    )
                }
                None => "Other".to_owned(),
            }
        }
    }
}

/// Compact token formatter (`950`, `12.4k`, `1.2M`).
pub fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Compact composer trigger shown when the engine has not emitted a `context` fullness ring yet.
pub fn button(app: &App, k: &Tokens) -> Option<V> {
    if app.state.context.is_some() {
        return None;
    }
    if app
        .bot()
        .is_some_and(|b| b.agent.as_ref().is_some_and(|a| !a.is_empty()))
    {
        return None;
    }
    Some(
        controls::button(k, BUTTON.to_owned(), "Inspect context window", false)
            .h(CONTROL_H)
            .pad_xy(SPACE_2, 0.0)
            .gap(SPACE_1)
            .hover_fill(k.bg_hover)
            .on_press(|app: &mut App| app.toggle(crate::app::Popover::Context))
            .child(
                text("Context")
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .weight(500)
                    .color(k.fg_muted),
            ),
    )
}

/// Popover showing the breakdown returned by `context_report`.
pub fn popover(app: &App, k: &Tokens) -> V {
    let anchor = if app.state.context.is_some() {
        super::METER
    } else if app
        .bot()
        .is_some_and(|b| b.agent.as_ref().is_none_or(Vec::is_empty))
    {
        BUTTON
    } else {
        "conversation-chip"
    };
    let mut card = overlay()
        .key(POPOVER)
        .role(Role::Dialog)
        .label("Context window breakdown")
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .anchor(anchor)
        .placement(
            Placement::default()
                .side(Side::Top)
                .cross(Cross::End)
                .gap(SPACE_2),
        )
        .on_dismiss(|app: &mut App| app.close_popover())
        .w(PANEL_W)
        .gap(SPACE_2)
        .pad(SPACE_3)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme));

    let head = row()
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .gap(SPACE_2)
        .child(words("Context window", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
        .child(
            controls::ghost(
                k,
                REFRESH.to_owned(),
                "Refresh context breakdown",
                "Refresh",
                app.state.context_report_loading,
            )
            .on_press(|app: &mut App| app.refresh_context_report()),
        );
    card = card.child(head);

    if let Some(err) = &app.state.context_report_error {
        return card.child(
            text(err.clone())
                .role(Role::Alert)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.danger),
        );
    }

    if app.state.context_report_loading && app.state.context_report.is_none() {
        return card.child(words(
            "Inspecting context…",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    }

    let Some(report) = &app.state.context_report else {
        return card.child(words(
            "No context report yet.",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    };

    card = card.child(report_body(report, k));
    card
}

fn report_body(report: &ContextReport, k: &Tokens) -> V {
    let budget = report.input_room.max(report.context_limit).max(1);
    let ratio = (report.total_tokens as f64 / budget as f64).clamp(0.0, 1.0);
    let pct = (ratio * 100.0).round() as u64;
    let near = report.auto_compaction_pending
        || (report.compaction_threshold > 0 && report.total_tokens >= report.compaction_threshold)
        || ratio >= super::RING_NEAR;
    let bar_ink = if near { k.warn } else { k.ink };
    let bar_w = PANEL_W - 2.0 * SPACE_3;

    let mut body = col().gap(SPACE_2);

    // Overall progress bar and totals.
    let summary_line = row()
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .child(
            words(
                format!(
                    "{} / {} tokens ({pct}%)",
                    format_tokens(report.total_tokens),
                    format_tokens(budget)
                ),
                SIZE_SMALL,
                LEADING_SMALL,
                if near { k.warn } else { k.fg },
            )
            .weight(500),
        );
    let track = row()
        .h(METER_H)
        .w_full()
        .radius(RADIUS_S)
        .fill(k.bg_soft_2)
        .clip()
        .child(
            el().h(METER_H)
                .w((bar_w * ratio as f32).max(if report.total_tokens > 0 {
                    SPACE_0
                } else {
                    0.0
                }))
                .radius(RADIUS_S)
                .fill(bar_ink),
        );
    body = body.child(summary_line).child(track);

    if report.auto_compaction_pending {
        body = body.child(
            row()
                .key("context-compaction-pending")
                .gap(SPACE_1)
                .align(Align::Center)
                .pad_xy(SPACE_2, SPACE_1)
                .radius(RADIUS_M)
                .fill(k.warn_soft)
                .child(sign(Glyph::CircleAlert, SIZE_SMALL, k.warn).shrink(0.0))
                .child(words(
                    "Auto-compaction queued for next turn",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.warn,
                )),
        );
    }

    // Per-segment breakdown.
    let mut segments = col()
        .key("context-segments")
        .gap(SPACE_1)
        .pad_xy(SPACE_2, SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_soft);

    let seg_total = report.total_tokens.max(1);
    for seg in &report.segments {
        let share = (seg.tokens as f64 / seg_total as f64).clamp(0.0, 1.0);
        let seg_pct = (share * 100.0).round() as u64;
        let label = segment_label(&seg.kind);
        segments = segments.child(
            row()
                .key(format!("context-seg-{}", seg.kind))
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .gap(SPACE_2)
                .child(words(label, SIZE_SMALL, LEADING_SMALL, k.fg))
                .child(words(
                    format!("{} ({seg_pct}%)", format_tokens(seg.tokens)),
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                )),
        );
    }
    if report.segments.is_empty() {
        segments = segments.child(words(
            "No segments recorded yet.",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    }
    body = body.child(segments);

    // Budget footer.
    let footer = col()
        .key("context-budget")
        .gap(SPACE_0)
        .child(budget_row("Context limit", report.context_limit, k))
        .child(budget_row("Input room", report.input_room, k))
        .child(budget_row("Output reserve", report.output_reservation, k))
        .child(budget_row("Compaction at", report.compaction_threshold, k));
    body.child(footer)
}

fn budget_row(name: &str, tokens: u64, k: &Tokens) -> V {
    row()
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .child(words(name, SIZE_SMALL, LEADING_SMALL, k.fg_muted))
        .child(words(
            format!("{} tokens", format_tokens(tokens)),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ))
}
