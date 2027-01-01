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
