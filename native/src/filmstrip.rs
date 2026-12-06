//! Visual step filmstrip viewer for routine and bot audit frames (`list_step_frames`,
//! `get_step_frame`).
//!
//! All rendering is strictly conditional: [`strip`] returns `None` when `frames` is empty so
//! screens without visual audit frames stay unchanged.

use crate::app::App;
use crate::controls::{mono, words};
use crate::tokens::*;
use serde_json::Value;
use weft::{Align, Cx, El, Role, Shadow, col, row, wrap_row};

/// One captured visual step in a routine or bot audit filmstrip (`list_step_frames`).
///
/// Holds bounded metadata only — never host filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFrame {
    pub id: String,
    pub step_index: u32,
    pub label: String,
    pub mime: String,
    pub bytes: u64,
    pub sha256: String,
    pub at_ms: u64,
}

/// One fetched visual step payload (`get_step_frame`): bounded metadata and encoded image bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFramePayload {
    pub frame: StepFrame,
    pub data: String,
}

fn parse_one_frame(item: &Value) -> Option<StepFrame> {
    let obj = item.as_object()?;
    let id = obj.get("id")?.as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let step_index = obj
        .get("stepIndex")
        .or_else(|| obj.get("step_index"))
        .and_then(Value::as_u64)
        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mime = obj
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let bytes = obj.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let sha256 = obj
        .get("sha256")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let at_ms = obj
        .get("atMs")
        .or_else(|| obj.get("at_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(StepFrame {
        id: id.to_owned(),
        step_index,
        label,
        mime,
        bytes,
        sha256,
        at_ms,
    })
}

/// Parses a `list_step_frames` response (`{ "frames": [...] }`).
///
/// Malformed entries and unexpected fields (such as host paths) are ignored without panicking.
pub fn parse_frames(value: &Value) -> Vec<StepFrame> {
    value
        .get("frames")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_one_frame).collect())
        .unwrap_or_default()
}

/// Parses a `get_step_frame` response containing frame metadata and base64 image data.
///
/// Accepts either flat fields (`{ "id": ..., "data": ... }`) or a nested `"frame"` object.
/// Returns `None` on malformed or incomplete payloads without panicking.
pub fn parse_frame_payload(value: &Value) -> Option<StepFramePayload> {
    let obj = value.as_object()?;
    let frame_val = obj.get("frame").unwrap_or(value);
    let frame = parse_one_frame(frame_val)?;
    let data = obj
        .get("data")
        .or_else(|| obj.get("dataBase64"))
        .and_then(Value::as_str)?
        .trim();
    if data.is_empty() {
        return None;
    }
    Some(StepFramePayload {
        frame,
        data: data.to_owned(),
    })
}

/// Formats a byte count in human-readable `B`, `KB`, or `MB` units.
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    }
}

fn step_number(frame: &StepFrame) -> u32 {
    frame.step_index.saturating_add(1)
}

fn frame_meta(frame: &StepFrame) -> String {
    let size = format_bytes(frame.bytes);
    if frame.mime.is_empty() {
        size
    } else {
        format!("{} · {size}", frame.mime)
    }
}

/// Renders a declarative `weft` filmstrip of visual audit steps.
///
/// Returns `None` when `frames` is empty so existing screens without visual frames stay unchanged.
pub fn strip(frames: &[StepFrame], selected: Option<&str>, cx: &Cx) -> Option<El<App>> {
    if frames.is_empty() {
        return None;
    }
    let k = Tokens::of(cx.scheme());
    let cards: Vec<El<App>> = frames
        .iter()
        .map(|frame| {
            let active = selected.is_some_and(|id| id == frame.id);
            let step = step_number(frame);
            let badge_label = format!("#{step}");
            let title = if frame.label.is_empty() {
                format!("Step {step}")
            } else {
                frame.label.clone()
            };
            let (card_fill, card_border, badge_fill, badge_ink) = if active {
                (k.warn_soft, k.mark, k.bg_raised, k.warn)
            } else {
                (k.bg_soft, k.border, k.bg_soft_2, k.fg_muted)
            };
            let badge = row()
                .pad_xy(SPACE_1, SPACE_0)
                .radius(RADIUS_S)
                .fill(badge_fill)
                .child(
                    words(badge_label, SIZE_SMALL, LEADING_SMALL, badge_ink).weight(WEIGHT_STRONG),
                );
            let header = row().gap(SPACE_2).align(Align::Center).child(badge).child(
                words(title, SIZE_UI, LEADING, k.fg).weight(if active {
                    WEIGHT_STRONG
                } else {
                    500
                }),
            );
            col()
                .key(format!("filmstrip-frame-{}", frame.id))
                .pad_xy(SPACE_3, SPACE_2)
                .gap(SPACE_1)
                .radius(RADIUS_M)
                .fill(card_fill)
                .shadow(Shadow::inset(
                    0.0,
                    0.0,
                    0.0,
                    if active { 1.5 } else { 1.0 },
                    card_border,
                ))
                .child(header)
                .child(words(
                    frame_meta(frame),
                    SIZE_SMALL,
                    LEADING_SMALL,
                    if active { k.warn } else { k.fg_muted },
                ))
        })
        .collect();

    Some(
        wrap_row()
            .key("filmstrip-strip")
            .role(Role::Group)
            .label("Step filmstrip")
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .children(cards),
    )
}

/// Renders bounded metadata details for one selected visual audit step.
pub fn detail(frame: &StepFrame, cx: &Cx) -> El<App> {
    let k = Tokens::of(cx.scheme());
    let step = step_number(frame);
    let title = if frame.label.is_empty() {
        format!("Step #{step}")
    } else {
        format!("#{step} · {}", frame.label)
    };
    let mut card = col()
        .key(format!("filmstrip-detail-{}", frame.id))
        .pad_xy(SPACE_3, SPACE_2)
        .gap(SPACE_1)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
        .child(words(title, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
        .child(words(
            frame_meta(frame),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    if !frame.sha256.is_empty() {
        let short: String = frame.sha256.chars().take(12).collect();
        card = card.child(mono(
            &format!("sha256:{short}"),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use weft::Scheme;

    #[test]
    fn parse_frames_handles_valid_empty_and_malformed_payloads() {
        assert!(parse_frames(&json!({})).is_empty());
        assert!(parse_frames(&json!({"frames": []})).is_empty());
        assert!(parse_frames(&json!({"frames": "invalid"})).is_empty());
        assert!(parse_frames(&json!(null)).is_empty());

        let payload = json!({
            "frames": [
                {
                    "id": "f1",
                    "stepIndex": 0,
                    "label": "Open dashboard",
                    "mime": "image/png",
                    "bytes": 2048,
                    "sha256": "abcdef0123456789",
                    "atMs": 1_700_000_000_000u64,
                    "path": "/Users/host/private/frame.png"
                },
                {
                    "id": "f2",
                    "step_index": 1,
                    "label": "Confirm form",
                    "mime": "image/webp",
                    "bytes": 1_572_864,
                    "sha256": "fedcba9876543210",
                    "at_ms": 1_700_000_005_000u64
                },
                {"id": "", "stepIndex": 2},
                {"stepIndex": 3, "label": "missing id"},
                42,
                null
            ]
        });

        let frames = parse_frames(&payload);
        assert_eq!(frames.len(), 2);
        assert_eq!(
            frames[0],
            StepFrame {
                id: "f1".to_owned(),
                step_index: 0,
                label: "Open dashboard".to_owned(),
                mime: "image/png".to_owned(),
                bytes: 2048,
                sha256: "abcdef0123456789".to_owned(),
                at_ms: 1_700_000_000_000,
            }
        );
        assert_eq!(
            frames[1],
            StepFrame {
                id: "f2".to_owned(),
                step_index: 1,
                label: "Confirm form".to_owned(),
                mime: "image/webp".to_owned(),
                bytes: 1_572_864,
                sha256: "fedcba9876543210".to_owned(),
                at_ms: 1_700_000_005_000,
            }
        );
        let debug = format!("{frames:?}");
        assert!(!debug.contains("/Users/host/private/frame.png"));
    }

    #[test]
    fn parse_frame_payload_handles_flat_nested_and_incomplete_inputs() {
        let flat = json!({
            "id": "f1",
            "stepIndex": 0,
            "label": "Capture",
            "mime": "image/png",
            "bytes": 512,
            "sha256": "deadbeef",
            "atMs": 1000,
            "data": "iVBORw0KGgo="
        });
        let parsed = parse_frame_payload(&flat).expect("flat payload");
        assert_eq!(parsed.frame.id, "f1");
        assert_eq!(parsed.data, "iVBORw0KGgo=");

        let nested = json!({
            "frame": {
                "id": "f2",
                "stepIndex": 1,
                "label": "Result",
                "mime": "image/jpeg",
                "bytes": 4096,
                "sha256": "cafebabe",
                "atMs": 2000
            },
            "dataBase64": "/9j/4AAQ"
        });
        let parsed = parse_frame_payload(&nested).expect("nested payload");
        assert_eq!(parsed.frame.id, "f2");
        assert_eq!(parsed.data, "/9j/4AAQ");

        assert!(parse_frame_payload(&json!({"id": "f1", "data": ""})).is_none());
        assert!(parse_frame_payload(&json!({"id": "f1"})).is_none());
        assert!(parse_frame_payload(&json!({"data": "abc"})).is_none());
    }

    #[test]
    fn format_bytes_formats_b_kb_and_mb() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(2560), "2.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 + 512 * 1024), "3.5 MB");
    }

    #[test]
    fn strip_returns_none_when_empty_and_some_when_populated() {
        let light = theme(Scheme::Light);
        let cx = Cx::new(&light, (800.0, 600.0), 1.0, false);
        assert!(strip(&[], None, &cx).is_none());

        let frames = vec![
            StepFrame {
                id: "f1".to_owned(),
                step_index: 0,
                label: "Open page".to_owned(),
                mime: "image/png".to_owned(),
                bytes: 2048,
                sha256: "abcdef0123456789".to_owned(),
                at_ms: 1000,
            },
            StepFrame {
                id: "f2".to_owned(),
                step_index: 1,
                label: "Submit".to_owned(),
                mime: "image/png".to_owned(),
                bytes: 4096,
                sha256: "1234567890abcdef".to_owned(),
                at_ms: 2000,
            },
        ];
        assert!(strip(&frames[..1], None, &cx).is_some());
        assert!(strip(&frames, Some("f2"), &cx).is_some());

        let dark = theme(Scheme::Dark);
        let dark_cx = Cx::new(&dark, (800.0, 600.0), 1.0, false);
        assert!(strip(&frames, Some("f1"), &dark_cx).is_some());
        let _ = detail(&frames[0], &dark_cx);
    }
}
