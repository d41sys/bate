//! Declarative, schema-bounded Surface and Elicitation data types shared between the service
//! (`appd`) and workplace connectors. Every type is pure structured data with strict length,
//! item-count, and depth caps — zero raw HTML, scripts, or WebViews.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

/// MIME type for declarative [`Notice`] Surface resources.
pub const NOTICE_MIME: &str = "application/vnd.bate.notice+json";
/// MIME type for declarative [`Frame`] Surface resources.
pub const FRAME_MIME: &str = "application/vnd.bate.frame+json";

pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_SUBTITLE_CHARS: usize = 300;
pub const MAX_STATUS_CHARS: usize = 64;
pub const MAX_NOTICE_BODY_CHARS: usize = 4096;
pub const MAX_NOTICE_METRICS: usize = 12;
pub const MAX_NOTICE_ACTIONS: usize = 4;
pub const MAX_METRIC_LABEL_CHARS: usize = 80;
pub const MAX_METRIC_VALUE_CHARS: usize = 120;
pub const MAX_ACTION_LABEL_CHARS: usize = 80;
pub const MAX_ACTION_TOOL_CHARS: usize = 80;
pub const MAX_ACTION_ARGS_BYTES: usize = 4096;
pub const MAX_FRAME_SECTIONS: usize = 16;
pub const MAX_SECTION_HEADING_CHARS: usize = 120;
pub const MAX_KV_ITEMS: usize = 32;
pub const MAX_LIST_ITEMS: usize = 50;
pub const MAX_LIST_ITEM_CHARS: usize = 300;
pub const MAX_PROGRESS_LABEL_CHARS: usize = 120;
pub const MAX_MARKDOWN_CHARS: usize = 8192;
pub const MAX_ELICITATION_MESSAGE_CHARS: usize = 2048;
pub const MAX_ELICITATION_FIELDS: usize = 16;
pub const MAX_FIELD_NAME_CHARS: usize = 64;
pub const MAX_FIELD_LABEL_CHARS: usize = 120;
pub const MAX_TEXT_FIELD_CHARS: usize = 4096;
pub const MAX_SELECT_OPTIONS: usize = 32;
pub const MAX_SELECT_OPTION_CHARS: usize = 120;
pub const MAX_JSON_DEPTH: usize = 16;

/// Visual emphasis level for a [`Notice`] surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSeverity {
    Info,
    Success,
    Warning,
    Error,
}

/// One labeled key-value pair displayed in a [`Notice`] or [`FrameSection::KeyValue`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Metric {
    pub label: String,
    pub value: String,
}

impl Metric {
    pub fn validate(&self) -> Result<(), String> {
        check_single_line("metric label", &self.label, MAX_METRIC_LABEL_CHARS, true)?;
        check_single_line("metric value", &self.value, MAX_METRIC_VALUE_CHARS, false)?;
        Ok(())
    }
}

/// Declarative action button offered by a [`Notice`] surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceAction {
    pub label: String,
    pub tool: String,
    #[serde(default)]
    pub args: Map<String, Value>,
}

impl SurfaceAction {
    pub fn validate(&self) -> Result<(), String> {
        check_single_line("action label", &self.label, MAX_ACTION_LABEL_CHARS, true)?;
        if !tool_name_ok(&self.tool) {
            return Err(format!(
                "action tool must match [a-zA-Z0-9_.:-]{{1..={MAX_ACTION_TOOL_CHARS}}}"
            ));
        }
        for value in self.args.values() {
            check_json_depth(value, 1)?;
        }
        let bytes = serde_json::to_vec(&self.args).map_err(|e| format!("action args: {e}"))?;
        if bytes.len() > MAX_ACTION_ARGS_BYTES {
            return Err(format!(
                "action args of {} bytes exceed {MAX_ACTION_ARGS_BYTES}",
                bytes.len()
            ));
        }
        Ok(())
    }
}

/// Declarative status/alert card (`application/vnd.bate.notice+json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Notice {
    pub severity: NoticeSeverity,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<Metric>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<SurfaceAction>,
}

impl Notice {
    pub fn validate(&self) -> Result<(), String> {
        check_single_line("title", &self.title, MAX_TITLE_CHARS, true)?;
        check_multiline("body", &self.body, MAX_NOTICE_BODY_CHARS)?;
        if self.metrics.len() > MAX_NOTICE_METRICS {
            return Err(format!(
                "notice has {} metrics, maximum is {MAX_NOTICE_METRICS}",
                self.metrics.len()
            ));
        }
        for metric in &self.metrics {
            metric.validate()?;
        }
        if self.actions.len() > MAX_NOTICE_ACTIONS {
            return Err(format!(
                "notice has {} actions, maximum is {MAX_NOTICE_ACTIONS}",
                self.actions.len()
            ));
        }
        for action in &self.actions {
            action.validate()?;
        }
        Ok(())
    }
}

/// One ordered section inside a declarative [`Frame`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FrameSection {
    KeyValue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<String>,
        items: Vec<Metric>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<String>,
        items: Vec<String>,
    },
    Progress {
        label: String,
        value: f64,
        max: f64,
    },
    Markdown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<String>,
        text: String,
    },
}

impl FrameSection {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            FrameSection::KeyValue { heading, items } => {
                if let Some(h) = heading {
                    check_single_line("section heading", h, MAX_SECTION_HEADING_CHARS, false)?;
                }
                if items.len() > MAX_KV_ITEMS {
                    return Err(format!(
                        "key_value section has {} items, maximum is {MAX_KV_ITEMS}",
                        items.len()
                    ));
                }
                for item in items {
                    item.validate()?;
                }
            }
            FrameSection::List { heading, items } => {
                if let Some(h) = heading {
                    check_single_line("section heading", h, MAX_SECTION_HEADING_CHARS, false)?;
                }
                if items.len() > MAX_LIST_ITEMS {
                    return Err(format!(
                        "list section has {} items, maximum is {MAX_LIST_ITEMS}",
                        items.len()
                    ));
                }
                for item in items {
                    check_single_line("list item", item, MAX_LIST_ITEM_CHARS, false)?;
                }
            }
            FrameSection::Progress { label, value, max } => {
                check_single_line("progress label", label, MAX_PROGRESS_LABEL_CHARS, true)?;
                if !value.is_finite() || !max.is_finite() {
                    return Err("progress `value` and `max` must be finite numbers".into());
                }
                if *max <= 0.0 {
                    return Err("progress `max` must be greater than 0".into());
                }
                if !(0.0..=*max).contains(value) {
                    return Err("progress `value` must be between 0 and `max`".into());
                }
            }
            FrameSection::Markdown { heading, text } => {
                if let Some(h) = heading {
                    check_single_line("section heading", h, MAX_SECTION_HEADING_CHARS, false)?;
                }
                check_multiline("markdown text", text, MAX_MARKDOWN_CHARS)?;
            }
        }
        Ok(())
    }
}

/// Declarative live status frame (`application/vnd.bate.frame+json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Frame {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default)]
    pub sections: Vec<FrameSection>,
}

impl Frame {
    pub fn validate(&self) -> Result<(), String> {
        check_single_line("title", &self.title, MAX_TITLE_CHARS, true)?;
        if let Some(subtitle) = &self.subtitle {
            check_single_line("subtitle", subtitle, MAX_SUBTITLE_CHARS, false)?;
        }
        if let Some(status) = &self.status {
            check_single_line("status", status, MAX_STATUS_CHARS, false)?;
        }
        if self.sections.len() > MAX_FRAME_SECTIONS {
            return Err(format!(
                "frame has {} sections, maximum is {MAX_FRAME_SECTIONS}",
                self.sections.len()
            ));
        }
        for section in &self.sections {
            section.validate()?;
        }
        Ok(())
    }
}

/// Declarative input control definition for an [`ElicitationField`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FieldKind {
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<usize>,
    },
    Number {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<f64>,
    },
    Boolean {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    Select {
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
}

impl FieldKind {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            FieldKind::Text {
                default,
                max_length,
            } => {
                if let Some(ml) = max_length
                    && !(1..=MAX_TEXT_FIELD_CHARS).contains(ml)
                {
                    return Err(format!(
                        "text field `maxLength` must be between 1 and {MAX_TEXT_FIELD_CHARS}"
                    ));
                }
                let cap = max_length.unwrap_or(MAX_TEXT_FIELD_CHARS);
                if let Some(d) = default {
                    check_multiline("text default", d, cap)?;
                }
            }
            FieldKind::Number { min, max, default } => {
                if let Some(lo) = min
                    && !lo.is_finite()
                {
                    return Err("number field `min` must be finite".into());
                }
                if let Some(hi) = max
                    && !hi.is_finite()
                {
                    return Err("number field `max` must be finite".into());
                }
                if let (Some(lo), Some(hi)) = (min, max)
                    && lo > hi
                {
                    return Err("number field `min` must not exceed `max`".into());
                }
                if let Some(d) = default {
                    if !d.is_finite() {
                        return Err("number field `default` must be finite".into());
                    }
                    if let Some(lo) = min
                        && d < lo
                    {
                        return Err("number field `default` is below `min`".into());
                    }
                    if let Some(hi) = max
                        && d > hi
                    {
                        return Err("number field `default` exceeds `max`".into());
                    }
                }
            }
            FieldKind::Boolean { default: _ } => {}
            FieldKind::Select { options, default } => {
                if !(1..=MAX_SELECT_OPTIONS).contains(&options.len()) {
                    return Err(format!(
                        "select field must have 1 to {MAX_SELECT_OPTIONS} options"
                    ));
                }
                let mut seen = HashSet::with_capacity(options.len());
                for opt in options {
                    check_single_line("select option", opt, MAX_SELECT_OPTION_CHARS, true)?;
                    if !seen.insert(opt.as_str()) {
                        return Err(format!("duplicate select option `{opt}`"));
                    }
                }
                if let Some(d) = default
                    && !seen.contains(d.as_str())
                {
                    return Err(format!("select default `{d}` is not in `options`"));
                }
            }
        }
        Ok(())
    }
}

/// One field inside an [`ElicitationRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElicitationField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub required: bool,
    pub kind: FieldKind,
}

impl ElicitationField {
    pub fn validate(&self) -> Result<(), String> {
        if !field_name_ok(&self.name) {
            return Err(format!(
                "field name must match [a-zA-Z0-9_-]{{1..={MAX_FIELD_NAME_CHARS}}}"
            ));
        }
        check_single_line("field label", &self.label, MAX_FIELD_LABEL_CHARS, true)?;
        self.kind.validate()
    }
}

/// Declarative structured input request compatible with MCP `elicitation/create`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElicitationRequest {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub fields: Vec<ElicitationField>,
}

impl ElicitationRequest {
    pub fn validate(&self) -> Result<(), String> {
        check_single_line("title", &self.title, MAX_TITLE_CHARS, true)?;
        if let Some(msg) = &self.message {
            check_multiline("message", msg, MAX_ELICITATION_MESSAGE_CHARS)?;
        }
        if !(1..=MAX_ELICITATION_FIELDS).contains(&self.fields.len()) {
            return Err(format!(
                "elicitation must have 1 to {MAX_ELICITATION_FIELDS} fields"
            ));
        }
        let mut names = HashSet::with_capacity(self.fields.len());
        for field in &self.fields {
            field.validate()?;
            if !names.insert(field.name.as_str()) {
                return Err(format!("duplicate field name `{}`", field.name));
            }
        }
        Ok(())
    }
}

/// Person's decision on an [`ElicitationRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

/// Person's response to an [`ElicitationRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElicitationResponse {
    pub action: ElicitationAction,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Value>,
}

impl ElicitationResponse {
    /// Validates this response against `req`, enforcing required fields, value types, ranges,
    /// select options, and rejecting unknown keys.
    pub fn validate_against(&self, req: &ElicitationRequest) -> Result<(), String> {
        req.validate()?;
        if self.action != ElicitationAction::Accept {
            if !self.values.is_empty() {
                return Err("values must be empty when elicitation is not accepted".into());
            }
            return Ok(());
        }
        let known: HashSet<&str> = req.fields.iter().map(|f| f.name.as_str()).collect();
        for key in self.values.keys() {
            if !known.contains(key.as_str()) {
                return Err(format!("unknown elicitation field `{key}`"));
            }
        }
        for field in &req.fields {
            let value = match self.values.get(&field.name) {
                None | Some(Value::Null) => {
                    if field.required {
                        return Err(format!("missing required field `{}`", field.name));
                    }
                    continue;
                }
                Some(v) => v,
            };
            match &field.kind {
                FieldKind::Text { max_length, .. } => {
                    let Some(s) = value.as_str() else {
                        return Err(format!("field `{}` must be a string", field.name));
                    };
                    let cap = max_length.unwrap_or(MAX_TEXT_FIELD_CHARS);
                    check_multiline(&field.name, s, cap)?;
                    if field.required && s.trim().is_empty() {
                        return Err(format!("required field `{}` must not be empty", field.name));
                    }
                }
                FieldKind::Number { min, max, .. } => {
                    let Some(n) = value.as_f64().filter(|n| n.is_finite()) else {
                        return Err(format!("field `{}` must be a finite number", field.name));
                    };
                    if let Some(lo) = min
                        && n < *lo
                    {
                        return Err(format!("field `{}` is below minimum {lo}", field.name));
                    }
                    if let Some(hi) = max
                        && n > *hi
                    {
                        return Err(format!("field `{}` exceeds maximum {hi}", field.name));
                    }
                }
                FieldKind::Boolean { .. } => {
                    if !value.is_boolean() {
                        return Err(format!("field `{}` must be a boolean", field.name));
                    }
                }
                FieldKind::Select { options, .. } => {
                    let Some(s) = value.as_str() else {
                        return Err(format!("field `{}` must be a string", field.name));
                    };
                    if !options.iter().any(|opt| opt == s) {
                        return Err(format!(
                            "field `{}` value `{s}` is not an allowed option",
                            field.name
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

fn check_single_line(
    field: &str,
    value: &str,
    max_chars: usize,
    required: bool,
) -> Result<(), String> {
    if required && value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{field} exceeds {max_chars} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "{field} must be single-line without control characters"
        ));
    }
    Ok(())
}

fn check_multiline(field: &str, value: &str, max_chars: usize) -> Result<(), String> {
    if value.chars().count() > max_chars {
        return Err(format!("{field} exceeds {max_chars} characters"));
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(format!("{field} contains disallowed control characters"));
    }
    Ok(())
}

fn tool_name_ok(tool: &str) -> bool {
    (1..=MAX_ACTION_TOOL_CHARS).contains(&tool.len())
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

fn field_name_ok(name: &str) -> bool {
    (1..=MAX_FIELD_NAME_CHARS).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn check_json_depth(value: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_JSON_DEPTH {
        return Err(format!(
            "JSON nesting exceeds maximum depth {MAX_JSON_DEPTH}"
        ));
    }
    match value {
        Value::Array(items) => {
            for item in items {
                check_json_depth(item, depth + 1)?;
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                check_json_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_notice() -> Notice {
        let mut args = Map::new();
        args.insert("target".into(), json!("release"));
        Notice {
            severity: NoticeSeverity::Success,
            title: "Build succeeded".into(),
            body: "All checks passed.\nReady to ship.".into(),
            metrics: vec![
                Metric {
                    label: "Duration".into(),
                    value: "12.4s".into(),
                },
                Metric {
                    label: "Warnings".into(),
                    value: "0".into(),
                },
            ],
            actions: vec![SurfaceAction {
                label: "Publish".into(),
                tool: "release.publish:v1".into(),
                args,
            }],
        }
    }

    fn sample_frame() -> Frame {
        Frame {
            title: "Deploy Pipeline".into(),
            subtitle: Some("Production cluster".into()),
            status: Some("running".into()),
            sections: vec![
                FrameSection::KeyValue {
                    heading: Some("Summary".into()),
                    items: vec![Metric {
                        label: "Region".into(),
                        value: "us-west-2".into(),
                    }],
                },
                FrameSection::List {
                    heading: Some("Steps".into()),
                    items: vec!["Build".into(), "Verify".into()],
                },
                FrameSection::Progress {
                    label: "Rollout".into(),
                    value: 3.0,
                    max: 4.0,
                },
                FrameSection::Markdown {
                    heading: Some("Notes".into()),
                    text: "## Status\nAll healthy.".into(),
                },
            ],
        }
    }

    fn sample_elicitation() -> ElicitationRequest {
        ElicitationRequest {
            title: "Configure environment".into(),
            message: Some("Choose the target settings.".into()),
            fields: vec![
                ElicitationField {
                    name: "env_name".into(),
                    label: "Environment".into(),
                    required: true,
                    kind: FieldKind::Text {
                        default: Some("staging".into()),
                        max_length: Some(32),
                    },
                },
                ElicitationField {
                    name: "replicas".into(),
                    label: "Replicas".into(),
                    required: true,
                    kind: FieldKind::Number {
                        min: Some(1.0),
                        max: Some(10.0),
                        default: Some(2.0),
                    },
                },
                ElicitationField {
                    name: "dry-run".into(),
                    label: "Dry run".into(),
                    required: false,
                    kind: FieldKind::Boolean {
                        default: Some(false),
                    },
                },
                ElicitationField {
                    name: "region".into(),
                    label: "Region".into(),
                    required: true,
                    kind: FieldKind::Select {
                        options: vec!["us-west".into(), "eu-central".into()],
                        default: Some("us-west".into()),
                    },
                },
            ],
        }
    }

    #[test]
    fn notice_round_trip_and_validation() {
        let notice = sample_notice();
        assert!(notice.validate().is_ok());

        let json_str = serde_json::to_string(&notice).unwrap();
        let parsed: Notice = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed, notice);

        let val: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(val["severity"], "success");
        assert_eq!(val["title"], "Build succeeded");
        assert_eq!(val["actions"][0]["tool"], "release.publish:v1");
    }

    #[test]
    fn notice_rejects_invalid_fields_and_unknown_keys() {
        // Unknown top-level field rejected.
        let with_extra = json!({
            "severity": "info",
            "title": "Ok",
            "body": "",
            "html": "<script>alert(1)</script>"
        });
        assert!(serde_json::from_value::<Notice>(with_extra).is_err());

        // Blank or multiline or oversize title rejected.
        for bad_title in [
            "",
            "   ",
            "line1\nline2",
            "bad\x00title",
            &"a".repeat(MAX_TITLE_CHARS + 1),
        ] {
            let mut n = sample_notice();
            n.title = bad_title.into();
            assert!(
                n.validate().is_err(),
                "expected error for title {bad_title:?}"
            );
        }

        // Body oversize or disallowed control char rejected.
        let mut n = sample_notice();
        n.body = "x".repeat(MAX_NOTICE_BODY_CHARS + 1);
        assert!(n.validate().is_err());
        n.body = "ok\x07bell".into();
        assert!(n.validate().is_err());

        // Excess metrics rejected.
        let mut n = sample_notice();
        n.metrics = (0..=MAX_NOTICE_METRICS)
            .map(|i| Metric {
                label: format!("m{i}"),
                value: "1".into(),
            })
            .collect();
        assert!(n.validate().is_err());

        // Oversize metric label/value rejected.
        let mut n = sample_notice();
        n.metrics = vec![Metric {
            label: "k".repeat(MAX_METRIC_LABEL_CHARS + 1),
            value: "1".into(),
        }];
        assert!(n.validate().is_err());
        n.metrics = vec![Metric {
            label: "k".into(),
            value: "v".repeat(MAX_METRIC_VALUE_CHARS + 1),
        }];
        assert!(n.validate().is_err());

        // Excess actions rejected.
        let mut n = sample_notice();
        n.actions = (0..=MAX_NOTICE_ACTIONS)
            .map(|i| SurfaceAction {
                label: format!("Act {i}"),
                tool: "do_it".into(),
                args: Map::new(),
            })
            .collect();
        assert!(n.validate().is_err());

        // Bad tool names rejected.
        for bad_tool in [
            "",
            "bad tool",
            "bad/tool",
            "bad\ntool",
            &"t".repeat(MAX_ACTION_TOOL_CHARS + 1),
        ] {
            let mut n = sample_notice();
            n.actions = vec![SurfaceAction {
                label: "Go".into(),
                tool: bad_tool.into(),
                args: Map::new(),
            }];
            assert!(
                n.validate().is_err(),
                "expected error for tool {bad_tool:?}"
            );
        }

        // Oversize action args rejected.
        let mut n = sample_notice();
        let mut big_args = Map::new();
        big_args.insert("blob".into(), json!("z".repeat(MAX_ACTION_ARGS_BYTES)));
        n.actions = vec![SurfaceAction {
            label: "Go".into(),
            tool: "run".into(),
            args: big_args,
        }];
        assert!(n.validate().is_err());

        // Deeply nested action args rejected.
        let mut deep = json!(1);
        for _ in 0..=MAX_JSON_DEPTH {
            deep = json!([deep]);
        }
        let mut deep_args = Map::new();
        deep_args.insert("x".into(), deep);
        let mut n = sample_notice();
        n.actions = vec![SurfaceAction {
            label: "Go".into(),
            tool: "run".into(),
            args: deep_args,
        }];
        assert!(n.validate().is_err());
    }

    #[test]
    fn frame_round_trip_and_validation() {
        let frame = sample_frame();
        assert!(frame.validate().is_ok());

        let json_str = serde_json::to_string(&frame).unwrap();
        let parsed: Frame = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed, frame);

        let val: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(val["sections"][0]["kind"], "key_value");
        assert_eq!(val["sections"][1]["kind"], "list");
        assert_eq!(val["sections"][2]["kind"], "progress");
        assert_eq!(val["sections"][3]["kind"], "markdown");
    }

    #[test]
    fn frame_rejects_caps_invalid_progress_and_unknown_fields() {
        // Unknown top-level field rejected.
        assert!(
            serde_json::from_value::<Frame>(json!({
                "title": "Status",
                "sections": [],
                "script": "bad"
            }))
            .is_err()
        );
        // Unknown section kind or extra field rejected.
        assert!(
            serde_json::from_value::<Frame>(json!({
                "title": "Status",
                "sections": [{"kind": "iframe", "src": "https://example.com"}]
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<Frame>(json!({
                "title": "Status",
                "sections": [{"kind": "markdown", "text": "hi", "extra": 1}]
            }))
            .is_err()
        );

        // Subtitle and status caps.
        let mut f = sample_frame();
        f.subtitle = Some("s".repeat(MAX_SUBTITLE_CHARS + 1));
        assert!(f.validate().is_err());
        let mut f = sample_frame();
        f.status = Some("s".repeat(MAX_STATUS_CHARS + 1));
        assert!(f.validate().is_err());

        // Section count cap.
        let mut f = sample_frame();
        f.sections = (0..=MAX_FRAME_SECTIONS)
            .map(|_| FrameSection::Markdown {
                heading: None,
                text: "ok".into(),
            })
            .collect();
        assert!(f.validate().is_err());

        // KeyValue item cap.
        let mut f = sample_frame();
        f.sections = vec![FrameSection::KeyValue {
            heading: None,
            items: (0..=MAX_KV_ITEMS)
                .map(|i| Metric {
                    label: format!("k{i}"),
                    value: "v".into(),
                })
                .collect(),
        }];
        assert!(f.validate().is_err());

        // List item count and length caps.
        let mut f = sample_frame();
        f.sections = vec![FrameSection::List {
            heading: None,
            items: vec!["x".into(); MAX_LIST_ITEMS + 1],
        }];
        assert!(f.validate().is_err());
        f.sections = vec![FrameSection::List {
            heading: None,
            items: vec!["x".repeat(MAX_LIST_ITEM_CHARS + 1)],
        }];
        assert!(f.validate().is_err());

        // Progress bounds: NaN, inf, max <= 0, value < 0, value > max.
        for (value, max) in [
            (f64::NAN, 10.0),
            (1.0, f64::INFINITY),
            (0.0, 0.0),
            (0.0, -5.0),
            (-0.1, 10.0),
            (10.1, 10.0),
        ] {
            let mut f = sample_frame();
            f.sections = vec![FrameSection::Progress {
                label: "Work".into(),
                value,
                max,
            }];
            assert!(
                f.validate().is_err(),
                "expected error for progress ({value}, {max})"
            );
        }

        // Markdown length cap.
        let mut f = sample_frame();
        f.sections = vec![FrameSection::Markdown {
            heading: None,
            text: "m".repeat(MAX_MARKDOWN_CHARS + 1),
        }];
        assert!(f.validate().is_err());
    }

    #[test]
    fn elicitation_request_and_response_round_trip_and_validation() {
        let req = sample_elicitation();
        assert!(req.validate().is_ok());

        let json_str = serde_json::to_string(&req).unwrap();
        let parsed: ElicitationRequest = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed, req);

        let val: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(val["fields"][0]["kind"]["type"], "text");
        assert_eq!(val["fields"][0]["kind"]["maxLength"], 32);
        assert_eq!(val["fields"][1]["kind"]["type"], "number");
        assert_eq!(val["fields"][2]["kind"]["type"], "boolean");
        assert_eq!(val["fields"][3]["kind"]["type"], "select");

        // Valid accept response.
        let mut values = BTreeMap::new();
        values.insert("env_name".into(), json!("prod"));
        values.insert("replicas".into(), json!(4));
        values.insert("dry-run".into(), json!(true));
        values.insert("region".into(), json!("eu-central"));
        let resp = ElicitationResponse {
            action: ElicitationAction::Accept,
            values,
        };
        assert!(resp.validate_against(&req).is_ok());

        let resp_json = serde_json::to_string(&resp).unwrap();
        let parsed_resp: ElicitationResponse = serde_json::from_str(&resp_json).unwrap();
        assert_eq!(parsed_resp, resp);

        // Decline and Cancel with empty values are valid.
        for action in [ElicitationAction::Decline, ElicitationAction::Cancel] {
            let r = ElicitationResponse {
                action,
                values: BTreeMap::new(),
            };
            assert!(r.validate_against(&req).is_ok());
        }
    }

    #[test]
    fn elicitation_rejects_malformed_requests_and_responses() {
        // Empty fields or > 16 fields rejected.
        let mut req = sample_elicitation();
        req.fields.clear();
        assert!(req.validate().is_err());

        req.fields = (0..=MAX_ELICITATION_FIELDS)
            .map(|i| ElicitationField {
                name: format!("f{i}"),
                label: format!("Field {i}"),
                required: false,
                kind: FieldKind::Boolean { default: None },
            })
            .collect();
        assert!(req.validate().is_err());

        // Duplicate field names rejected.
        let mut req = sample_elicitation();
        req.fields[1].name = req.fields[0].name.clone();
        assert!(req.validate().is_err());

        // Invalid field name characters rejected.
        for bad_name in [
            "",
            "a.b",
            "a b",
            "a\nb",
            &"x".repeat(MAX_FIELD_NAME_CHARS + 1),
        ] {
            let mut req = sample_elicitation();
            req.fields[0].name = bad_name.into();
            assert!(
                req.validate().is_err(),
                "expected error for field {bad_name:?}"
            );
        }

        // Invalid select options and default rejected.
        let mut req = sample_elicitation();
        req.fields[3].kind = FieldKind::Select {
            options: vec![],
            default: None,
        };
        assert!(req.validate().is_err());
        req.fields[3].kind = FieldKind::Select {
            options: vec!["a".into(), "a".into()],
            default: None,
        };
        assert!(req.validate().is_err());
        req.fields[3].kind = FieldKind::Select {
            options: vec!["a".into()],
            default: Some("b".into()),
        };
        assert!(req.validate().is_err());

        // Invalid number min/max/default rejected.
        let mut req = sample_elicitation();
        req.fields[1].kind = FieldKind::Number {
            min: Some(10.0),
            max: Some(5.0),
            default: None,
        };
        assert!(req.validate().is_err());
        req.fields[1].kind = FieldKind::Number {
            min: Some(1.0),
            max: Some(5.0),
            default: Some(9.0),
        };
        assert!(req.validate().is_err());

        // Unknown fields in JSON rejected.
        assert!(
            serde_json::from_value::<ElicitationRequest>(json!({
                "title": "Ask",
                "fields": [],
                "unknown": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ElicitationResponse>(json!({
                "action": "accept",
                "values": {},
                "extra": 1
            }))
            .is_err()
        );

        // Response validation failures against valid request.
        let req = sample_elicitation();

        // Missing required field.
        let mut missing = BTreeMap::new();
        missing.insert("env_name".into(), json!("prod"));
        missing.insert("replicas".into(), json!(2));
        let r = ElicitationResponse {
            action: ElicitationAction::Accept,
            values: missing,
        };
        assert!(r.validate_against(&req).is_err());

        // Wrong type for number/boolean/text/select, out-of-range number, invalid option, unknown key.
        let valid_base = || {
            let mut m = BTreeMap::new();
            m.insert("env_name".into(), json!("prod"));
            m.insert("replicas".into(), json!(2));
            m.insert("region".into(), json!("us-west"));
            m
        };

        let mut bad_num = valid_base();
        bad_num.insert("replicas".into(), json!("two"));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: bad_num,
            }
            .validate_against(&req)
            .is_err()
        );

        let mut oob_num = valid_base();
        oob_num.insert("replicas".into(), json!(99));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: oob_num,
            }
            .validate_against(&req)
            .is_err()
        );

        let mut bad_bool = valid_base();
        bad_bool.insert("dry-run".into(), json!("yes"));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: bad_bool,
            }
            .validate_against(&req)
            .is_err()
        );

        let mut bad_select = valid_base();
        bad_select.insert("region".into(), json!("ap-south"));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: bad_select,
            }
            .validate_against(&req)
            .is_err()
        );

        let mut too_long_text = valid_base();
        too_long_text.insert("env_name".into(), json!("a".repeat(33)));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: too_long_text,
            }
            .validate_against(&req)
            .is_err()
        );

        let mut extra_key = valid_base();
        extra_key.insert("injected".into(), json!("nope"));
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Accept,
                values: extra_key,
            }
            .validate_against(&req)
            .is_err()
        );

        // Decline with non-empty values rejected.
        assert!(
            ElicitationResponse {
                action: ElicitationAction::Decline,
                values: valid_base(),
            }
            .validate_against(&req)
            .is_err()
        );
    }
}
