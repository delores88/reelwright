//! The scene templates of the first film (`docs/SLICE.md`). Each is a QuickJS script in the house
//! look plus a JSON schema for its `params`. Both are compiled into the binary; the same files sit in
//! `crates/rw-motion/templates/` for the script-writing session to read.

use serde_json::Value;

pub struct Template {
    pub name: &'static str,
    pub source: &'static str,
    pub schema: &'static str,
}

/// Helpers every template shares (palette, easing, narration timing, text layout, backdrop).
pub const PRELUDE: &str = include_str!("../templates/prelude.js");

pub const TEMPLATES: [Template; 4] = [
    Template { name: "title", source: include_str!("../templates/title.js"), schema: include_str!("../templates/title.schema.json") },
    Template { name: "statement", source: include_str!("../templates/statement.js"), schema: include_str!("../templates/statement.schema.json") },
    Template { name: "units_stack", source: include_str!("../templates/units_stack.js"), schema: include_str!("../templates/units_stack.schema.json") },
    Template { name: "bar_chart", source: include_str!("../templates/bar_chart.js"), schema: include_str!("../templates/bar_chart.schema.json") },
];

pub fn get(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.name == name)
}

pub fn names() -> Vec<&'static str> {
    TEMPLATES.iter().map(|t| t.name).collect()
}

/// Lower-case words with punctuation removed, the way the templates match a phrase inside a line.
fn words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| w.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '%' || *c == '$').collect::<String>())
        .collect()
}

/// True when `phrase` is a run of consecutive words of `text`.
fn phrase_in(text: &str, phrase: &str) -> bool {
    let (a, b): (Vec<String>, Vec<String>) = (words(text), words(phrase).into_iter().filter(|w| !w.is_empty()).collect());
    !b.is_empty() && a.windows(b.len()).any(|w| w == b.as_slice())
}

/// Checks `params` against the template's schema and against the rules a schema cannot state.
/// Returns every problem found, each a plain sentence that names the field.
pub fn validate(template: &Template, params: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    let schema: Value = serde_json::from_str(template.schema).expect("built-in schema is valid JSON");
    crate::schema::check(&schema, params, "params", &mut errs);
    if !errs.is_empty() {
        return errs;
    }
    let s = |k: &str| params.get(k).and_then(Value::as_str);
    match template.name {
        "title" => {
            if let (Some(title), Some(accent)) = (s("title"), s("accent")) {
                if !phrase_in(title, accent) {
                    errs.push(format!("params.accent: \"{accent}\" must be words that appear together in the title \"{title}\""));
                }
            }
        }
        "statement" => {
            if let (Some(text), Some(hi)) = (s("text"), s("highlight")) {
                if !phrase_in(text, hi) {
                    errs.push(format!("params.highlight: \"{hi}\" must be words that appear together in the text \"{text}\""));
                }
            }
        }
        "units_stack" => {
            let total: u64 = params["stacks"].as_array().map(|a| a.iter().filter_map(|x| x["count"].as_u64()).sum()).unwrap_or(0);
            if total > 300 {
                errs.push(format!("params.stacks: the counts add up to {total}; this template draws one unit per count and allows 300 in all (use bar_chart for larger numbers)"));
            }
        }
        "bar_chart" => {
            let bars = params["bars"].as_array().map(Vec::len).unwrap_or(0);
            if !params["bars"].as_array().is_some_and(|a| a.iter().any(|b| b["value"].as_f64().unwrap_or(0.0) > 0.0)) {
                errs.push("params.bars: at least one value must be above zero".to_string());
            }
            if let Some(i) = params.get("callout").and_then(|c| c["bar"].as_u64()) {
                if i as usize >= bars {
                    errs.push(format!("params.callout.bar: is {i}, but there are {bars} bars (the first bar is 0)"));
                }
            }
        }
        _ => {}
    }
    errs
}
