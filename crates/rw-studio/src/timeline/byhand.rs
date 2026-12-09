//! Values the user set by hand (ARCHITECTURE D17; docs/TIMELINE.md section 2). The film's chat
//! sets every value; one the user changed in a dock is listed by its dotted path in the item's
//! `effects.set_by_hand`, and stays theirs until they let the AI set it again. When the chat
//! writes the edit itself and changes such a value while its path is still listed, the app puts
//! the user's value back and says so. A write that also takes the path off the list is the user's
//! own request through the chat, so it stays.
use serde::Serialize;
use serde_json::{Map, Value};

/// The key of an item's (and Finish's) list of hand-set paths.
pub const BY_HAND: &str = "set_by_hand";

/// A hand-set value the app put back after a write from outside changed it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Kept {
    pub item: String,
    /// The set_by_hand path (`audio.cleanup`, `item.speed`).
    pub field: String,
    /// The user's value, as it is again (null when they had none there).
    pub value: Value,
}

/// An item with hand-set values that a write from outside deleted (or replaced by an item with
/// another id), so the Studio says "removed". Undo takes back the whole write. A clip and its linked sound are one of these.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Replaced {
    pub item: String,
    /// The item's kind: clip, title or image.
    pub kind: String,
    /// The paths it listed as set by hand (with its linked sound's), sorted.
    pub fields: Vec<String>,
}

/// What the app kept of the user's own values when the chat wrote the edit.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct ByHand {
    pub kept: Vec<Kept>,
    pub replaced: Vec<Replaced>,
}

impl ByHand {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.replaced.is_empty()
    }
}

/// The paths an item lists as set by hand.
pub fn hand_of(item: &Value) -> Vec<String> {
    item.get("effects").and_then(|e| e.get(BY_HAND)).and_then(Value::as_array).map(|l| l.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// Where a path lives: `item.speed` is the item's own field, any other path is in its effects.
fn split(path: &str) -> (bool, Vec<&str>) {
    match path.strip_prefix("item.") {
        Some(rest) => (true, rest.split('.').collect()),
        None => (false, path.split('.').collect()),
    }
}

/// The value at a hand-set path of an item.
pub fn value_at<'a>(item: &'a Value, path: &str) -> Option<&'a Value> {
    let (own, keys) = split(path);
    let mut v = if own { item } else { item.get("effects")? };
    for k in keys {
        v = v.get(k)?;
    }
    Some(v)
}

/// Put `value` at a path of an item (or take the key away for none).
fn put(item: &mut Value, path: &str, value: Option<&Value>) {
    let (own, keys) = split(path);
    let Some((last, parents)) = keys.split_last() else {
        return;
    };
    let Some(obj) = item.as_object_mut() else {
        return;
    };
    let mut at: &mut Map<String, Value> = if own {
        obj
    } else {
        if !obj.get("effects").is_some_and(Value::is_object) {
            if value.is_none() {
                return;
            }
            obj.insert("effects".into(), Value::Object(Map::new()));
        }
        obj.get_mut("effects").and_then(Value::as_object_mut).expect("an object")
    };
    for k in parents {
        if !at.get(*k).is_some_and(Value::is_object) {
            if value.is_none() {
                return;
            }
            at.insert((*k).to_owned(), Value::Object(Map::new()));
        }
        at = at.get_mut(*k).and_then(Value::as_object_mut).expect("an object");
    }
    match value {
        Some(v) => {
            at.insert((*last).to_owned(), v.clone());
        }
        None => {
            at.remove(*last);
        }
    }
}

/// Whether two values say the same (numbers by value, so 1 and 1.0 are one value).
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None | Some(Value::Null), None | Some(Value::Null)) => true,
        (Some(Value::Number(x)), Some(Value::Number(y))) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
            _ => x == y,
        },
        (Some(Value::Array(x)), Some(Value::Array(y))) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(Some(x), Some(y))),
        (Some(Value::Object(x)), Some(Value::Object(y))) => x.len() == y.len() && x.iter().all(|(k, v)| same(Some(v), y.get(k))),
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn items(t: &Value) -> impl Iterator<Item = &Value> {
    t.get("tracks").and_then(Value::as_array).into_iter().flatten().filter_map(|tr| tr.get("items").and_then(Value::as_array)).flatten()
}

fn find_mut<'a>(t: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    t.get_mut("tracks")?.as_array_mut()?.iter_mut().filter_map(|tr| tr.get_mut("items").and_then(Value::as_array_mut)).flatten().find(|i| i.get("id").and_then(Value::as_str) == Some(id))
}

/// Put back in `after` (an edit as the chat wrote it) each hand-set value of `before` that it
/// changed while the path is still listed, and report those, and the items with hand-set values
/// that it no longer has. Both are edits as JSON (docs/TIMELINE.md section 2).
pub fn keep(before: &Value, after: &mut Value) -> ByHand {
    let mut out = ByHand::default();
    for was in items(before) {
        let hand = hand_of(was);
        if hand.is_empty() {
            continue;
        }
        let id = was.get("id").and_then(Value::as_str).unwrap_or_default();
        let Some(now) = find_mut(after, id) else {
            // A clip and its linked sound went together: one clip, with both halves' paths.
            let link = was.get("link").and_then(Value::as_str);
            if let Some(pair) = out.replaced.iter_mut().find(|r| link == Some(r.item.as_str())) {
                pair.fields.extend(hand);
                pair.fields.sort();
                pair.fields.dedup();
                continue;
            }
            let kind = was.get("kind").and_then(Value::as_str).unwrap_or("clip").to_owned();
            out.replaced.push(Replaced { item: id.to_owned(), kind, fields: hand });
            continue;
        };
        let still = hand_of(now);
        for path in hand.iter().filter(|p| still.contains(p)) {
            let theirs = value_at(was, path);
            if !same(theirs, value_at(now, path)) {
                put(now, path, theirs);
                out.kept.push(Kept { item: id.to_owned(), field: path.clone(), value: theirs.cloned().unwrap_or(Value::Null) });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit(items: Value) -> Value {
        json!({ "version": 1, "tracks": [{ "id": "V1", "kind": "video", "items": items }] })
    }

    #[test]
    fn paths_reach_effects_and_the_items_own_fields() {
        let mut c = json!({ "id": "c", "speed": 2.0, "effects": { "color": { "gain": [1, 0.5, 0] }, "set_by_hand": ["color.gain"] } });
        assert_eq!(value_at(&c, "item.speed"), Some(&json!(2.0)));
        assert_eq!(value_at(&c, "color.gain"), Some(&json!([1, 0.5, 0])));
        assert_eq!(value_at(&c, "audio.cleanup"), None);
        put(&mut c, "audio.cleanup", Some(&json!(0.6)));
        put(&mut c, "item.speed", Some(&json!(1.0)));
        put(&mut c, "color.gain", None);
        assert_eq!(c, json!({ "id": "c", "speed": 1.0, "effects": { "color": {}, "audio": { "cleanup": 0.6 }, "set_by_hand": ["color.gain"] } }));
        // Taking away what isn't there makes nothing.
        let mut t = json!({ "id": "t" });
        put(&mut t, "audio.cleanup", None);
        assert_eq!(t, json!({ "id": "t" }));
        assert_eq!(hand_of(&c), vec!["color.gain"]);
        assert!(same(Some(&json!(1)), Some(&json!(1.0))) && same(None, Some(&Value::Null)) && !same(Some(&json!(0)), None));
    }

    #[test]
    fn a_hand_set_value_changed_unasked_is_put_back_and_one_released_stays() {
        let before = edit(json!([
            { "id": "c1", "kind": "clip", "speed": 1.0, "effects": { "exposure": 0.4, "audio": { "cleanup": 1.0 }, "set_by_hand": ["audio.cleanup", "exposure", "item.speed"] } },
            { "id": "c2", "kind": "clip", "effects": { "warmth": 0.2, "set_by_hand": ["warmth"] } },
            { "id": "c3", "kind": "clip", "effects": { "warmth": 0.2 } }
        ]));
        let mut after = edit(json!([
            // Cleanup and speed changed while listed: put back. Exposure left alone. Saturation not hand-set.
            { "id": "c1", "kind": "clip", "speed": 2.0, "effects": { "exposure": 0.4, "saturation": 0.3, "audio": { "cleanup": 0.35 }, "set_by_hand": ["audio.cleanup", "exposure", "item.speed"] } },
            // The user asked the chat: it took the path off the list, so its value stays.
            { "id": "c2", "kind": "clip", "effects": { "warmth": 0.6 } },
            { "id": "c3", "kind": "clip", "effects": { "warmth": 0.9 } }
        ]));
        let r = keep(&before, &mut after);
        assert_eq!(
            r.kept,
            vec![Kept { item: "c1".into(), field: "audio.cleanup".into(), value: json!(1.0) }, Kept { item: "c1".into(), field: "item.speed".into(), value: json!(1.0) }]
        );
        assert!(r.replaced.is_empty());
        let items: Vec<&Value> = items(&after).collect();
        assert_eq!(items[0]["effects"]["audio"]["cleanup"], json!(1.0));
        assert_eq!(items[0]["speed"], json!(1.0));
        assert_eq!(items[0]["effects"]["saturation"], json!(0.3), "a value the user didn't set stays the chat's");
        assert_eq!(items[1]["effects"]["warmth"], json!(0.6));
        assert_eq!(items[2]["effects"]["warmth"], json!(0.9));
    }

    #[test]
    fn items_with_hand_set_values_that_go_are_reported() {
        let before = json!({ "version": 1, "tracks": [
            { "id": "V1", "kind": "video", "items": [
                { "id": "c1", "kind": "clip", "link": "c1a", "effects": { "exposure": 0.2, "set_by_hand": ["exposure"] } },
                { "id": "t1", "kind": "title", "text": "Hi", "effects": { "set_by_hand": ["item.text"] } },
                { "id": "c2", "kind": "clip", "effects": {} }
            ] },
            { "id": "A1", "kind": "audio", "items": [
                { "id": "c1a", "kind": "clip", "link": "c1", "effects": { "gain_db": -3, "set_by_hand": ["gain_db"] } }
            ] }
        ] });
        // The chat made the edit anew: new ids, the title gone. The clip and its sound are one.
        let mut after = edit(json!([{ "id": "n1", "kind": "clip", "effects": {} }]));
        let r = keep(&before, &mut after);
        assert!(r.kept.is_empty());
        assert_eq!(
            r.replaced,
            vec![
                Replaced { item: "c1".into(), kind: "clip".into(), fields: vec!["exposure".into(), "gain_db".into()] },
                Replaced { item: "t1".into(), kind: "title".into(), fields: vec!["item.text".into()] }
            ]
        );
        assert_eq!(after, edit(json!([{ "id": "n1", "kind": "clip", "effects": {} }])), "nothing is put back into a new edit");
    }
}
