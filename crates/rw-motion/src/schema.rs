//! A small JSON Schema checker for the template parameter schemas in `templates/*.schema.json`.
//!
//! It covers exactly the keywords those files use: `type`, `properties`, `required`,
//! `additionalProperties: false`, `items`, `minItems`, `maxItems`, `minLength`, `maxLength`,
//! `minimum`, `maximum` and `enum`. Anything else (`description`, `examples`, `$schema`, `title`) is
//! documentation and is ignored. The schema files stay standard JSON Schema, so the script-writing
//! session and any off-the-shelf validator read them the same way.

use serde_json::Value;

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Appends one plain-language message per problem, each starting with the path of the value at fault
/// (`params.stacks[2].count: ...`).
pub fn check(schema: &Value, value: &Value, path: &str, errs: &mut Vec<String>) {
    if let Some(want) = schema.get("type").and_then(Value::as_str) {
        let got = type_name(value);
        let ok = want == got || (want == "number" && got == "integer");
        if !ok {
            errs.push(format!("{path}: must be {} {want}, but is {} {got}", article(want), article(got)));
            return;
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            let list: Vec<String> = options.iter().map(|o| o.to_string()).collect();
            errs.push(format!("{path}: must be one of {}", list.join(", ")));
        }
    }
    match value {
        Value::String(s) => {
            let n = s.chars().count() as u64;
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                if n < min {
                    errs.push(format!("{path}: must be at least {min} character(s) long, but is {n}"));
                }
            }
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                if n > max {
                    errs.push(format!("{path}: must be at most {max} characters long, but is {n}"));
                }
            }
        }
        Value::Number(num) => {
            let x = num.as_f64().unwrap_or(f64::NAN);
            if let Some(min) = schema.get("minimum").and_then(Value::as_f64) {
                if !(x >= min) {
                    errs.push(format!("{path}: must be at least {min}, but is {num}"));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(Value::as_f64) {
                if !(x <= max) {
                    errs.push(format!("{path}: must be at most {max}, but is {num}"));
                }
            }
        }
        Value::Array(items) => {
            let n = items.len() as u64;
            if let Some(min) = schema.get("minItems").and_then(Value::as_u64) {
                if n < min {
                    errs.push(format!("{path}: needs at least {min} item(s), but has {n}"));
                }
            }
            if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
                if n > max {
                    errs.push(format!("{path}: allows at most {max} items, but has {n}"));
                }
            }
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    check(item_schema, item, &format!("{path}[{i}]"), errs);
                }
            }
        }
        Value::Object(map) => {
            let props = schema.get("properties").and_then(Value::as_object);
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for key in required.iter().filter_map(Value::as_str) {
                    if !map.contains_key(key) {
                        errs.push(format!("{path}: is missing \"{key}\""));
                    }
                }
            }
            for (key, v) in map {
                match props.and_then(|p| p.get(key)) {
                    Some(sub) => check(sub, v, &format!("{path}.{key}"), errs),
                    None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => {
                        let known: Vec<&str> = props.map(|p| p.keys().map(String::as_str).collect()).unwrap_or_default();
                        errs.push(format!("{path}: has no field \"{key}\" (fields: {})", known.join(", ")));
                    }
                    None => {}
                }
            }
        }
        _ => {}
    }
}

fn article(type_name: &str) -> &'static str {
    if matches!(type_name.chars().next(), Some('a' | 'e' | 'i' | 'o' | 'u')) { "an" } else { "a" }
}
