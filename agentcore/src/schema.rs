//! Lightweight JSON Schema (Draft 2020-12 subset) validator for tool-call arguments.
//! Zero external dependencies beyond `serde_json`.

use serde_json::Value;
use std::cmp::Ordering;

/// Maximum nesting depth for recursive validation and structural equality checks.
const MAX_DEPTH: usize = 32;

/// Checks the supported keywords in `schema` and returns path-qualified errors.
/// An empty vector means no violation was found.
pub fn validate(schema: &Value, instance: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    validate_at(schema, instance, "", 0, &mut errors);
    errors
}

// Returns false if any applicable constraint could not be checked.
fn validate_at(
    schema: &Value,
    instance: &Value,
    path: &str,
    depth: usize,
    errors: &mut Vec<String>,
) -> bool {
    if depth > MAX_DEPTH {
        push_err(
            errors,
            path,
            &format!("validation exceeded maximum depth of {MAX_DEPTH}"),
        );
        return true;
    }

    let obj = match schema {
        Value::Bool(true) => return true,
        Value::Bool(false) => {
            push_err(errors, path, "value is disallowed by schema");
            return true;
        }
        Value::Object(obj) => obj,
        _ => return false,
    };
    let mut complete = obj.keys().all(|key| is_checked_or_annotation(key));

    if let Some(ty) = obj.get("type") {
        match ty {
            Value::String(expected) => {
                if !matches_type(expected, instance) {
                    push_err(
                        errors,
                        path,
                        &format!("expected {expected}, got {}", type_name(instance)),
                    );
                }
            }
            Value::Array(types) => {
                let expected: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
                if !expected.is_empty() && !expected.iter().any(|t| matches_type(t, instance)) {
                    let msg = if expected.len() == 1 {
                        format!("expected {}, got {}", expected[0], type_name(instance))
                    } else {
                        format!(
                            "expected one of {}, got {}",
                            expected.join(", "),
                            type_name(instance)
                        )
                    };
                    push_err(errors, path, &msg);
                }
            }
            _ => {}
        }
    }

    if let Some(expected) = obj.get("const")
        && !json_equal(expected, instance, 0)
    {
        push_err(
            errors,
            path,
            &format!("expected {expected}, got {instance}"),
        );
    }

    if let Some(Value::Array(allowed)) = obj.get("enum")
        && !allowed.iter().any(|v| json_equal(v, instance, 0))
    {
        let choices: Vec<String> = allowed.iter().map(Value::to_string).collect();
        push_err(
            errors,
            path,
            &format!("must be one of [{}], got {instance}", choices.join(", ")),
        );
    }

    if let Value::Object(map) = instance {
        if let Some(Value::Array(required)) = obj.get("required") {
            for req in required {
                if let Some(key) = req.as_str()
                    && !map.contains_key(key)
                {
                    let child = join_field(path, key);
                    errors.push(format!("missing required field '{child}'"));
                }
            }
        }

        let properties = obj.get("properties").and_then(Value::as_object);
        if let Some(props) = properties {
            for (key, prop_schema) in props {
                if let Some(val) = map.get(key) {
                    let child = join_field(path, key);
                    complete &= validate_at(prop_schema, val, &child, depth + 1, errors);
                }
            }
        }

        // Without matching patterns, we cannot tell which keys are additional.
        if let Some(additional) = obj.get("additionalProperties")
            && obj
                .get("patternProperties")
                .and_then(Value::as_object)
                .is_none_or(|patterns| patterns.is_empty())
        {
            for (key, val) in map {
                if properties.is_some_and(|props| props.contains_key(key)) {
                    continue;
                }
                match additional {
                    Value::Bool(true) => {}
                    Value::Bool(false) => {
                        let child = join_field(path, key);
                        errors.push(format!("unexpected field '{child}'"));
                    }
                    sub @ Value::Object(_) => {
                        let child = join_field(path, key);
                        complete &= validate_at(sub, val, &child, depth + 1, errors);
                    }
                    _ => {}
                }
            }
        }
    }

    if let Value::Array(items_val) = instance {
        if let Some(min) = obj.get("minItems").and_then(Value::as_u64)
            && (items_val.len() as u64) < min
        {
            push_err(
                errors,
                path,
                &format!("must have at least {min} items, got {}", items_val.len()),
            );
        }
        if let Some(max) = obj.get("maxItems").and_then(Value::as_u64)
            && (items_val.len() as u64) > max
        {
            push_err(
                errors,
                path,
                &format!("must have at most {max} items, got {}", items_val.len()),
            );
        }
        if let Some(item_schema) = obj.get("items")
            && (item_schema.is_object() || item_schema.is_boolean())
        {
            for (idx, elem) in items_val.iter().enumerate() {
                let child = join_index(path, idx);
                complete &= validate_at(item_schema, elem, &child, depth + 1, errors);
            }
        }
    }

    if let Value::String(text) = instance {
        let len = text.chars().count() as u64;
        if let Some(min) = obj.get("minLength").and_then(Value::as_u64)
            && len < min
        {
            push_err(
                errors,
                path,
                &format!("must be at least {min} characters long, got {len}"),
            );
        }
        if let Some(max) = obj.get("maxLength").and_then(Value::as_u64)
            && len > max
        {
            push_err(
                errors,
                path,
                &format!("must be at most {max} characters long, got {len}"),
            );
        }
    }

    if let Value::Number(num) = instance {
        if let Some(Value::Number(bound)) = obj.get("minimum")
            && compare_numbers(num, bound) == Some(Ordering::Less)
        {
            push_err(errors, path, &format!("must be >= {bound}, got {num}"));
        }
        if let Some(Value::Number(bound)) = obj.get("maximum")
            && compare_numbers(num, bound) == Some(Ordering::Greater)
        {
            push_err(errors, path, &format!("must be <= {bound}, got {num}"));
        }
        if let Some(Value::Number(bound)) = obj.get("exclusiveMinimum")
            && matches!(
                compare_numbers(num, bound),
                Some(Ordering::Less | Ordering::Equal)
            )
        {
            push_err(errors, path, &format!("must be > {bound}, got {num}"));
        }
        if let Some(Value::Number(bound)) = obj.get("exclusiveMaximum")
            && matches!(
                compare_numbers(num, bound),
                Some(Ordering::Greater | Ordering::Equal)
            )
        {
            push_err(errors, path, &format!("must be < {bound}, got {num}"));
        }
    }

    if let Some(Value::Array(subs)) = obj.get("allOf") {
        for sub in subs {
            complete &= validate_at(sub, instance, path, depth + 1, errors);
        }
    }

    for (keyword, exclusive) in [("anyOf", false), ("oneOf", true)] {
        let Some(Value::Array(subs)) = obj.get(keyword) else {
            continue;
        };
        if subs.is_empty() {
            continue;
        }

        let mut matches = 0;
        let mut possible_match = false;
        for sub in subs {
            let mut sub_errors = Vec::new();
            let checked = validate_at(sub, instance, path, depth + 1, &mut sub_errors);
            if sub_errors.is_empty() {
                if checked {
                    matches += 1;
                    if !exclusive {
                        break;
                    }
                } else {
                    possible_match = true;
                }
            }
        }
        if matches == 0 && !possible_match {
            push_err(
                errors,
                path,
                &format!("did not match any allowed schema in {keyword}"),
            );
        } else if exclusive && matches > 1 {
            push_err(
                errors,
                path,
                &format!("matched {matches} schemas in oneOf, expected exactly 1"),
            );
        } else if possible_match && (exclusive || matches == 0) {
            complete = false;
        }
    }
    complete
}

fn is_checked_or_annotation(keyword: &str) -> bool {
    matches!(
        keyword,
        "type"
            | "const"
            | "enum"
            | "required"
            | "properties"
            | "additionalProperties"
            | "items"
            | "minItems"
            | "maxItems"
            | "minLength"
            | "maxLength"
            | "minimum"
            | "maximum"
            | "exclusiveMinimum"
            | "exclusiveMaximum"
            | "allOf"
            | "anyOf"
            | "oneOf"
            | "$schema"
            | "$id"
            | "$anchor"
            | "$dynamicAnchor"
            | "$vocabulary"
            | "$defs"
            | "definitions"
            | "$comment"
            | "title"
            | "description"
            | "default"
            | "deprecated"
            | "readOnly"
            | "writeOnly"
            | "examples"
            | "contentEncoding"
            | "contentMediaType"
            | "contentSchema"
    )
}

fn push_err(errors: &mut Vec<String>, path: &str, msg: &str) {
    if path.is_empty() {
        errors.push(msg.to_owned());
    } else {
        errors.push(format!("field '{path}': {msg}"));
    }
}

fn join_field(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn join_index(path: &str, idx: usize) -> String {
    format!("{path}[{idx}]")
}

fn is_integer(value: &Value) -> bool {
    value.as_i64().is_some()
        || value.as_u64().is_some()
        || value
            .as_f64()
            .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
}

fn matches_type(expected: &str, instance: &Value) -> bool {
    match expected {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "string" => instance.is_string(),
        "number" => instance.is_number(),
        "integer" => is_integer(instance),
        _ => false,
    }
}

fn type_name(instance: &Value) -> &'static str {
    match instance {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn compare_numbers(a: &serde_json::Number, b: &serde_json::Number) -> Option<Ordering> {
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return Some(x.cmp(&y));
    }
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return Some(x.cmp(&y));
    }
    if a.is_i64() && b.is_u64() {
        return Some(Ordering::Less);
    }
    if a.is_u64() && b.is_i64() {
        return Some(Ordering::Greater);
    }
    let x = a.as_f64()?;
    let y = b.as_f64()?;
    x.partial_cmp(&y)
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    const TWO_POW_63: f64 = (1u64 << 63) as f64;
    const TWO_POW_64: f64 = (1u128 << 64) as f64;

    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return x == y;
    }
    if (a.is_i64() && b.is_u64()) || (a.is_u64() && b.is_i64()) {
        return false;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => {
            if x != y {
                return false;
            }
            if let Some(xi) = a.as_i64() {
                return y.fract() == 0.0
                    && (i64::MIN as f64..TWO_POW_63).contains(&y)
                    && xi == y as i64;
            }
            if let Some(yi) = b.as_i64() {
                return x.fract() == 0.0
                    && (i64::MIN as f64..TWO_POW_63).contains(&x)
                    && yi == x as i64;
            }
            if let Some(xu) = a.as_u64() {
                return y.fract() == 0.0 && (0.0..TWO_POW_64).contains(&y) && xu == y as u64;
            }
            if let Some(yu) = b.as_u64() {
                return x.fract() == 0.0 && (0.0..TWO_POW_64).contains(&x) && yu == x as u64;
            }
            true
        }
        _ => false,
    }
}

fn json_equal(a: &Value, b: &Value, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => numbers_equal(x, y),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| json_equal(x, y, depth + 1))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .all(|(k, v)| ys.get(k).is_some_and(|w| json_equal(v, w, depth + 1)))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn boolean_schemas_allow_or_reject_all_values() {
        assert!(validate(&json!(true), &json!({"anything": 123})).is_empty());
        assert!(validate(&json!(true), &json!(null)).is_empty());
        let errs = validate(&json!(false), &json!("hello"));
        assert_eq!(errs, vec!["value is disallowed by schema"]);
    }

    #[test]
    fn validates_single_and_union_types_and_distinguishes_integer_from_number() {
        assert!(validate(&json!({"type": "null"}), &json!(null)).is_empty());
        assert!(validate(&json!({"type": "boolean"}), &json!(true)).is_empty());
        assert!(validate(&json!({"type": "object"}), &json!({})).is_empty());
        assert!(validate(&json!({"type": "array"}), &json!([])).is_empty());
        assert!(validate(&json!({"type": "string"}), &json!("ok")).is_empty());
        assert!(validate(&json!({"type": "number"}), &json!(42)).is_empty());
        assert!(validate(&json!({"type": "number"}), &json!(2.5)).is_empty());
        assert!(validate(&json!({"type": "integer"}), &json!(42)).is_empty());
        assert!(validate(&json!({"type": "integer"}), &json!(-7)).is_empty());
        assert!(validate(&json!({"type": "integer"}), &json!(4.0)).is_empty());

        let float_as_int = validate(&json!({"type": "integer"}), &json!(1.5));
        assert_eq!(float_as_int, vec!["expected integer, got number"]);

        let str_as_int = validate(
            &json!({"type": "object", "properties": {"offset": {"type": "integer"}}}),
            &json!({"offset": "10"}),
        );
        assert_eq!(
            str_as_int,
            vec!["field 'offset': expected integer, got string"]
        );

        let union = json!({"type": ["string", "null"]});
        assert!(validate(&union, &json!("ok")).is_empty());
        assert!(validate(&union, &json!(null)).is_empty());
        let bad_union = validate(&union, &json!(5));
        assert_eq!(bad_union, vec!["expected one of string, null, got number"]);
    }

    #[test]
    fn validates_const_and_enum_with_numeric_equality() {
        let c = json!({"const": 1});
        assert!(validate(&c, &json!(1)).is_empty());
        assert!(validate(&c, &json!(1.0)).is_empty());
        assert_eq!(validate(&c, &json!(2)), vec!["expected 1, got 2"]);

        let e = json!({"enum": ["up", "down", 1]});
        assert!(validate(&e, &json!("up")).is_empty());
        assert!(validate(&e, &json!(1.0)).is_empty());
        let errs = validate(&e, &json!("left"));
        assert_eq!(
            errs,
            vec![r#"must be one of ["up", "down", 1], got "left""#]
        );
    }

    #[test]
    fn validates_required_properties_nested_paths_and_additional_properties() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 3,
                    "items": {
                        "type": "object",
                        "properties": {
                            "old": {"type": "string"},
                            "new": {"type": "string"}
                        },
                        "required": ["old", "new"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["path"],
            "additionalProperties": {"type": "boolean"}
        });

        // Valid call with optional extra boolean allowed by schema additionalProperties.
        assert!(
            validate(
                &schema,
                &json!({
                    "path": "a.rs",
                    "edits": [{"old": "a", "new": "b"}],
                    "dryRun": true
                })
            )
            .is_empty()
        );

        // Missing root required field + bad nested element + unexpected nested key + bad additionalProperties.
        let errs = validate(
            &schema,
            &json!({
                "edits": [{"old": 123, "extra": true}],
                "dryRun": "yes"
            }),
        );
        assert!(
            errs.contains(&"missing required field 'path'".to_owned()),
            "{errs:?}"
        );
        assert!(
            errs.contains(&"missing required field 'edits[0].new'".to_owned()),
            "{errs:?}"
        );
        assert!(
            errs.contains(&"field 'edits[0].old': expected string, got number".to_owned()),
            "{errs:?}"
        );
        assert!(
            errs.contains(&"unexpected field 'edits[0].extra'".to_owned()),
            "{errs:?}"
        );
        assert!(
            errs.contains(&"field 'dryRun': expected boolean, got string".to_owned()),
            "{errs:?}"
        );

        // Array bounds.
        let empty = validate(&schema, &json!({"path": "a.rs", "edits": []}));
        assert_eq!(
            empty,
            vec!["field 'edits': must have at least 1 items, got 0"]
        );

        let too_many = validate(
            &schema,
            &json!({
                "path": "a.rs",
                "edits": [
                    {"old": "a", "new": "1"},
                    {"old": "b", "new": "2"},
                    {"old": "c", "new": "3"},
                    {"old": "d", "new": "4"}
                ]
            }),
        );
        assert_eq!(
            too_many,
            vec!["field 'edits': must have at most 3 items, got 4"]
        );
    }

    #[test]
    fn validates_numeric_bounds_and_unicode_string_lengths() {
        let num_schema = json!({
            "type": "number",
            "minimum": 1,
            "maximum": 10
        });
        assert!(validate(&num_schema, &json!(1)).is_empty());
        assert!(validate(&num_schema, &json!(10)).is_empty());
        assert_eq!(
            validate(&num_schema, &json!(0)),
            vec!["must be >= 1, got 0"]
        );
        assert_eq!(
            validate(&num_schema, &json!(10.5)),
            vec!["must be <= 10, got 10.5"]
        );

        let excl_schema = json!({
            "type": "number",
            "exclusiveMinimum": 0,
            "exclusiveMaximum": 5
        });
        assert!(validate(&excl_schema, &json!(0.1)).is_empty());
        assert!(validate(&excl_schema, &json!(4.9)).is_empty());
        assert_eq!(
            validate(&excl_schema, &json!(0)),
            vec!["must be > 0, got 0"]
        );
        assert_eq!(
            validate(&excl_schema, &json!(5)),
            vec!["must be < 5, got 5"]
        );

        // Unicode scalar count: "é😀" is 2 chars (6 UTF-8 bytes).
        let str_schema = json!({"type": "string", "minLength": 2, "maxLength": 3});
        assert!(validate(&str_schema, &json!("é😀")).is_empty());
        assert_eq!(
            validate(&str_schema, &json!("😀")),
            vec!["must be at least 2 characters long, got 1"]
        );
        assert_eq!(
            validate(&str_schema, &json!("é😀é😀")),
            vec!["must be at most 3 characters long, got 4"]
        );
    }

    #[test]
    fn validates_all_of_any_of_and_one_of() {
        let all = json!({
            "allOf": [
                {"type": "object", "required": ["a"]},
                {"type": "object", "required": ["b"]}
            ]
        });
        assert!(validate(&all, &json!({"a": 1, "b": 2})).is_empty());
        assert_eq!(
            validate(&all, &json!({"a": 1})),
            vec!["missing required field 'b'"]
        );

        let any = json!({
            "anyOf": [
                {"type": "string"},
                {"type": "integer"}
            ]
        });
        assert!(validate(&any, &json!("hi")).is_empty());
        assert!(validate(&any, &json!(7)).is_empty());
        assert_eq!(
            validate(&any, &json!(false)),
            vec!["did not match any allowed schema in anyOf"]
        );

        let one = json!({
            "oneOf": [
                {"type": "integer", "minimum": 0},
                {"type": "integer", "maximum": 10}
            ]
        });
        assert!(validate(&one, &json!(-5)).is_empty());
        assert!(validate(&one, &json!(20)).is_empty());
        assert_eq!(
            validate(&one, &json!(5)),
            vec!["matched 2 schemas in oneOf, expected exactly 1"]
        );
        assert_eq!(
            validate(&one, &json!("no")),
            vec!["did not match any allowed schema in oneOf"]
        );
    }

    #[test]
    fn one_of_does_not_count_unchecked_references_as_ambiguous() {
        let schema = json!({
            "$defs": {
                "Path": {"required": ["path"]},
                "Pattern": {"required": ["pattern"]}
            },
            "oneOf": [
                {"type": "object", "$ref": "#/$defs/Path"},
                {"type": "object", "$ref": "#/$defs/Pattern"}
            ]
        });
        let errors = validate(&schema, &json!({"path": "a.rs"}));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            validate(&schema, &json!(["a.rs"])),
            vec!["did not match any allowed schema in oneOf"]
        );
    }

    #[test]
    fn one_of_does_not_count_unchecked_nested_constraints_as_ambiguous() {
        let schema = json!({
            "oneOf": [
                {"properties": {"name": {"type": "string", "pattern": "^a"}}},
                {"properties": {"name": {"type": "string", "pattern": "^b"}}}
            ]
        });
        let errors = validate(&schema, &json!({"name": "alpha"}));
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn pattern_properties_are_not_rejected_as_additional_properties() {
        for additional in [json!(false), json!({"type": "boolean"})] {
            let schema = json!({
                "properties": {"label": {"type": "string"}},
                "patternProperties": {"^count_": {"type": "integer"}},
                "additionalProperties": additional
            });
            let errors = validate(&schema, &json!({"count_done": 1}));
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(
                validate(&schema, &json!({"label": 1})),
                vec!["field 'label': expected string, got number"]
            );
        }
    }

    #[test]
    fn recursion_depth_cap_stops_deeply_nested_schemas_without_overflow() {
        let mut schema = json!({"type": "string"});
        let mut instance = json!("leaf");
        for _ in 0..40 {
            schema = json!({"type": "object", "properties": {"n": schema}});
            instance = json!({"n": instance});
        }
        let errs = validate(&schema, &instance);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(
            errs[0].contains("maximum depth"),
            "expected depth cap error, got {errs:?}"
        );
    }
}
