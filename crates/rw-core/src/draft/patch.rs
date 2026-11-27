//! RFC 6902 add, remove and replace within the draft envelope.
use super::{Invalid, Result, Value};
use rw_agents::session::director_tools::{MAX_DRAFT_EDIT_PATH_BYTES, MAX_DRAFT_EDITS};

pub(super) fn apply(draft: &mut Value, edits: &Value) -> Result<()> {
    let operations = edits
        .as_array()
        .filter(|ops| (1..=MAX_DRAFT_EDITS).contains(&ops.len()))
        .ok_or_else(|| {
            Invalid::at(
                "/edits",
                format!("Supply 1 to {MAX_DRAFT_EDITS} draft edits."),
            )
        })?;
    for (i, edit) in operations.iter().enumerate() {
        apply_one(draft, edit).map_err(|reason| Invalid::at(&format!("/edits/{i}"), reason))?;
    }
    if serde_json::to_vec(draft)?.len() > 2 * 1024 * 1024 {
        return Err(Invalid::at("", "The revised draft exceeds 2 MiB.").into());
    }
    Ok(())
}

fn index(key: &str) -> Option<usize> {
    if key.is_empty()
        || (key.len() > 1 && key.starts_with('0'))
        || !key.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    key.parse().ok()
}

fn apply_one(draft: &mut Value, edit: &Value) -> std::result::Result<(), &'static str> {
    let fields = edit.as_object().ok_or("Supply an edit object.")?;
    let op = edit["op"]
        .as_str()
        .ok_or("Choose add, remove or replace.")?;
    let value = match op {
        "add" | "replace" if fields.len() == 3 && fields.contains_key("value") => edit.get("value"),
        "remove" if fields.len() == 2 => None,
        _ => {
            return Err("Use op and path for remove. Supply op, path and value for add or replace.");
        }
    };
    let path = edit["path"]
        .as_str()
        .filter(|path| (1..=MAX_DRAFT_EDIT_PATH_BYTES).contains(&path.len()))
        .ok_or("Supply a nonempty JSON Pointer within the path size limit.")?;
    let first = path
        .strip_prefix('/')
        .and_then(|tail| tail.split('/').next());
    if !matches!(first, Some("script" | "style" | "brand" | "aspect_ratio")) {
        return Err("Choose a path under /script, /style, /brand or /aspect_ratio.");
    }
    let mut bytes = path.bytes();
    while let Some(c) = bytes.next() {
        if c == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
            return Err("Escape a tilde as ~0 and a slash inside a key as ~1.");
        }
    }
    let (parent, encoded) = path.rsplit_once('/').unwrap();
    let key = encoded.replace("~1", "/").replace("~0", "~");
    match draft.pointer_mut(parent) {
        Some(Value::Object(fields)) => {
            if op != "add" && !fields.contains_key(&key) {
                return Err("The selected property does not exist.");
            }
            if let Some(value) = value {
                fields.insert(key, value.clone());
            } else {
                fields.remove(&key);
            }
        }
        Some(Value::Array(items)) => {
            let i = if op == "add" && key == "-" {
                items.len()
            } else {
                index(&key).ok_or("Choose an array index, or use - to append with add.")?
            };
            if i > items.len() || (op != "add" && i == items.len()) {
                return Err("That array index is outside the selected list.");
            }
            match (op, value) {
                ("add", Some(v)) => items.insert(i, v.clone()),
                ("replace", Some(v)) => items[i] = v.clone(),
                ("remove", None) => {
                    items.remove(i);
                }
                _ => unreachable!("validated draft operation"),
            }
        }
        _ => return Err("The selected parent must be an existing object or list."),
    }
    Ok(())
}
