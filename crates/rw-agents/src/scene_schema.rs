//! Structural validation for the bundled, offline Draft 2020-12 scene schema.
//! Only local references are supported. The vocabulary test walks every schema
//! (including the two chart schemas) so an added assertion cannot go unnoticed.
use crate::scene_v2::Issue;
use serde_json::Value;
use std::sync::LazyLock;

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("scene-v2.schema.json")).expect("valid built-in v2 schema")
});

pub(super) fn check(value: &Value) -> Vec<Issue> {
    errors(&SCHEMA, value, "")
}

pub(crate) fn check_layer(layer: &Value) -> Vec<Issue> {
    errors(&SCHEMA["$defs"]["layer"], layer, "")
}

/// Design definitions and scene layers share these exact property schemas.
pub(super) fn design_field(name: &str, value: &Value, path: &str) -> Vec<Issue> {
    match name {
        "ease" | "effect" | "transition" => errors(&SCHEMA["$defs"][name], value, path),
        _ => vec![Issue::new(path, "Unknown design property.")],
    }
}

fn errors(schema: &Value, value: &Value, path: &str) -> Vec<Issue> {
    let mut issues = Vec::new();
    validate(schema, value, path, &mut issues);
    issues
}

fn field(path: &str, name: &str) -> String {
    format!("{path}/{}", name.replace('~', "~0").replace('/', "~1"))
}

fn issue(issues: &mut Vec<Issue>, path: &str, message: impl Into<String>) {
    issues.push(Issue {
        path: path.into(),
        message: message.into(),
    });
}

fn resolved(schema: &Value) -> &Value {
    match schema.get("$ref").and_then(Value::as_str) {
        Some(reference) => SCHEMA
            .pointer(reference.strip_prefix('#').expect("local reference"))
            .expect("built-in reference resolves"),
        None => schema,
    }
}

fn has_type(value: &Value, kind: &str) -> bool {
    match kind {
        "integer" => value.as_f64().is_some_and(|x| x.fract() == 0.0),
        "number" => value.is_number(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        _ => unreachable!("unsupported built-in type {kind}"),
    }
}

fn equal(actual: &Value, expected: &Value) -> bool {
    // The schema's numeric constants are small integers; 2.0 and 2 are equal in JSON Schema.
    if actual.is_number() && expected.is_number() {
        actual.as_f64() == expected.as_f64()
    } else {
        actual == expected
    }
}

// All patterns in the versioned schema are fixed lexical forms.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    match pattern {
        r"\S" => text.chars().any(|ch| !ch.is_whitespace()),
        "^[A-Za-z0-9_-]+$" => {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        }
        "^[0-9a-f]+$" => {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }
        "^#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$" => text.strip_prefix('#').is_some_and(|hex| {
            matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
        }),
        r"^\$\S.*$" => text.strip_prefix('$').is_some_and(|name| {
            name.chars().next().is_some_and(|c| !c.is_whitespace())
                && !name.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        }),
        _ => unreachable!("unsupported built-in pattern {pattern}"),
    }
}

fn validate(schema: &Value, value: &Value, path: &str, issues: &mut Vec<Issue>) {
    let schema = resolved(schema);
    if let Some(allowed) = schema.as_bool() {
        if !allowed {
            issue(issues, path, "Omit this field for this scene timing.");
        }
        return;
    }
    if let Some(kind) = schema["type"].as_str() {
        if !has_type(value, kind) {
            issue(issues, path, format!("Expected a JSON {kind}."));
            return;
        }
    }
    if let Some(expected) = schema.get("const") {
        if !equal(value, expected) {
            issue(issues, path, format!("Expected {expected}."));
        }
    }
    if let Some(choices) = schema["enum"].as_array() {
        if !choices.iter().any(|c| equal(value, c)) {
            let names: Vec<_> = choices.iter().map(Value::to_string).collect();
            issue(issues, path, format!("Choose one of {}.", names.join(", ")));
        }
    }
    if let Some(predicate) = schema.get("if") {
        let branch = if errors(predicate, value, path).is_empty() {
            "then"
        } else {
            "else"
        };
        if let Some(rule) = schema.get(branch) {
            validate(rule, value, path, issues);
        }
    }
    let variant = schema["oneOf"]
        .as_array()
        .and_then(|variants| select_variant(variants, value, path, issues));
    if let Some(map) = value.as_object() {
        if let Some(required) = schema["required"].as_array() {
            for name in required.iter().map(|s| s.as_str().expect("field name")) {
                if !map.contains_key(name) {
                    issue(
                        issues,
                        &field(path, name),
                        format!("Add the required field '{name}'."),
                    );
                }
            }
        }
        for (name, item) in map {
            let child = field(path, name);
            if let Some(rule) = schema["properties"].get(name) {
                validate(rule, item, &child, issues);
            } else if schema["additionalProperties"] == false
                || (schema["unevaluatedProperties"] == false
                    && variant.and_then(|s| s["properties"].get(name)).is_none())
            {
                issue(
                    issues,
                    &child,
                    format!("Unknown field '{name}' for this object."),
                );
            }
        }
    }
    if let Some(items) = value.as_array() {
        length(
            schema,
            items.len(),
            "minItems",
            "maxItems",
            "items",
            path,
            issues,
        );
        let prefix = schema["prefixItems"].as_array();
        for (i, item) in items.iter().enumerate() {
            if let Some(rule) = prefix
                .and_then(|p| p.get(i))
                .or_else(|| schema.get("items"))
            {
                validate(rule, item, &format!("{path}/{i}"), issues);
            }
        }
    }
    if let Some(text) = value.as_str() {
        length(
            schema,
            text.chars().count(),
            "minLength",
            "maxLength",
            "characters",
            path,
            issues,
        );
        if let Some(pattern) = schema["pattern"].as_str() {
            if !pattern_matches(pattern, text) {
                let message = match pattern {
                    r"\S" => "Enter nonblank text.",
                    "^[A-Za-z0-9_-]+$" => {
                        "Use only ASCII letters, digits, hyphens and underscores in this identifier."
                    }
                    "^[0-9a-f]+$" => "Use the lowercase hexadecimal SHA-256 from the asset index.",
                    _ => "Use a hex color (#RRGGBB or #RRGGBBAA) or a $palette token.",
                };
                issue(issues, path, message);
            }
        }
    }
    if let Some(n) = value.as_f64() {
        for (key, description) in [
            ("minimum", "at least"),
            ("maximum", "at most"),
            ("exclusiveMinimum", "greater than"),
            ("exclusiveMaximum", "less than"),
        ] {
            if let Some(bound) = schema[key].as_f64() {
                let valid = match key {
                    "minimum" => n >= bound,
                    // u64::MAX rounds up to 2^64 as f64. Preserve the actual JSON integer boundary.
                    "maximum" if schema[key].as_u64() == Some(u64::MAX) => {
                        value.as_u64().is_some() || n < bound
                    }
                    "maximum" => n <= bound,
                    "exclusiveMinimum" => n > bound,
                    _ => n < bound,
                };
                if !valid {
                    issue(
                        issues,
                        path,
                        format!("Use a number {description} {}.", schema[key]),
                    );
                }
            }
        }
    }
}

fn length(
    schema: &Value,
    n: usize,
    min: &str,
    max: &str,
    units: &str,
    path: &str,
    issues: &mut Vec<Issue>,
) {
    if let Some(bound) = schema[min].as_u64() {
        if (n as u64) < bound {
            issue(issues, path, format!("Expected at least {bound} {units}."));
        }
    }
    if let Some(bound) = schema[max].as_u64() {
        if n as u64 > bound {
            issue(issues, path, format!("Expected at most {bound} {units}."));
        }
    }
}

// A branch contradicted by a present discriminator cannot match. Prefer the
// branch the writer selected when explaining a bad trim, missing field, etc.
fn select_variant<'a>(
    variants: &'a [Value],
    value: &Value,
    path: &str,
    issues: &mut Vec<Issue>,
) -> Option<&'a Value> {
    let mut closest = None;
    let mut shortest = usize::MAX;
    let mut matching = None;
    for variant in variants {
        let props = variant["properties"].as_object();
        let disagrees = props.into_iter().flatten().any(|(name, rule)| {
            value.get(name).is_some_and(|v| {
                rule.get("const").is_some_and(|c| !equal(c, v))
                    || rule["enum"]
                        .as_array()
                        .is_some_and(|xs| !xs.iter().any(|x| equal(v, x)))
            })
        });
        if disagrees {
            continue;
        }
        let errs = errors(variant, value, path);
        if errs.is_empty() {
            if matching.is_some() {
                issue(
                    issues,
                    path,
                    "Specify exactly one of the permitted alternatives.",
                );
                return None;
            }
            matching = Some(variant);
        } else if errs.len() < shortest {
            shortest = errs.len();
            closest = Some((variant, errs));
        }
    }
    if let Some(selected) = matching {
        return Some(selected);
    }
    if let Some((variant, errs)) = closest {
        issues.extend(errs);
        return Some(variant);
    }

    // All tagged branches disagreed. Find the first discriminator the data
    // failed to narrow, so the diagnostic points at e.g. /shape, not the scene.
    let mut remaining: Vec<_> = variants.iter().collect();
    for name in ["kind", "shape", "chart", "source"] {
        let Some(actual) = value.get(name) else {
            continue;
        };
        let mut choices = Vec::new();
        let narrowed: Vec<_> = remaining
            .iter()
            .copied()
            .filter(|branch| {
                let rule = &branch["properties"][name];
                let vals = rule
                    .get("const")
                    .into_iter()
                    .chain(rule["enum"].as_array().into_iter().flatten());
                let mut matches = false;
                for val in vals {
                    choices.push(val.to_string());
                    matches |= equal(val, actual);
                }
                matches
            })
            .collect();
        if choices.is_empty() {
            continue;
        }
        if narrowed.is_empty() {
            choices.sort();
            choices.dedup();
            issue(
                issues,
                &field(path, name),
                format!("Choose one of {}.", choices.join(", ")),
            );
            return None;
        }
        remaining = narrowed;
    }
    issue(issues, path, "The fields do not match an available option.");
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inspect_builtin(schema: &Value) {
        if schema.is_boolean() {
            return;
        }
        for (keyword, val) in schema.as_object().expect("schema object").iter() {
            match keyword.as_str() {
                "$schema" | "title" | "description" | "examples" => {}
                "$ref" => {
                    assert_eq!(
                        schema.as_object().unwrap().len(),
                        1,
                        "references are standalone"
                    );
                    resolved(schema);
                }
                "$defs" | "properties" => {
                    for child in val.as_object().unwrap().values() {
                        inspect_builtin(child);
                    }
                }
                "oneOf" | "prefixItems" => {
                    for child in val.as_array().unwrap() {
                        inspect_builtin(child);
                    }
                }
                "items" | "if" | "then" | "else" => inspect_builtin(val),
                "pattern" => {
                    pattern_matches(val.as_str().unwrap(), "");
                }
                "type" => {
                    has_type(&Value::Null, val.as_str().unwrap());
                }
                "unevaluatedProperties" => {
                    assert_eq!(val, false);
                    assert!(
                        schema["oneOf"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|branch| branch["properties"].is_object()
                                && branch.get("oneOf").is_none())
                    );
                }
                "additionalProperties" => assert_eq!(val, false),
                "const" | "enum" | "required" | "minItems" | "maxItems" | "minLength"
                | "maxLength" | "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                }
                _ => panic!("unimplemented v2 schema keyword: {keyword}"),
            }
        }
    }

    #[test]
    fn schema_vocabulary_and_chart_data_stay_in_sync() {
        inspect_builtin(&SCHEMA);
        for (name, source) in [
            (
                "bars",
                include_str!("../../rw-motion/templates/bar_chart.schema.json"),
            ),
            (
                "stacks",
                include_str!("../../rw-motion/templates/units_stack.schema.json"),
            ),
        ] {
            assert_eq!(
                SCHEMA["$defs"][name],
                serde_json::from_str::<Value>(source).unwrap()
            );
        }
    }

    #[test]
    fn diagnostics_follow_the_selected_layer_type_and_escape_pointers() {
        let layer = json!({"id":"camera","kind":"video","asset":"f".repeat(64),
            "in_ms":0,"out_ms":400,"audio":{"enabled":true,"gain":5},"text":"unexpected","a/b~c":false});
        let errors = check_layer(&layer);
        let paths: Vec<_> = errors.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["/audio/gain", "/a~1b~0c", "/text"]);
        let invalid = json!({"id":"fill","kind":"shape","shape":"video","fill":"#040506"});
        assert!(
            check_layer(&invalid)
                .iter()
                .any(|e| e.path == "/shape" && e.message.contains("rect"))
        );
    }
}
