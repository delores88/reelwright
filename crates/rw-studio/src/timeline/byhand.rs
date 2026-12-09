//! Values the user set by hand (ARCHITECTURE D17; docs/TIMELINE.md section 2). The film's chat
//! sets every value; one the user changed in a dock is listed by its dotted path in the item's
//! `effects.set_by_hand`, and stays theirs until they let the AI set it again. When the chat
//! writes the edit itself and changes such a value while its path is still listed, the app puts
//! the user's value back and says so. A write that also takes the path off the list is the user's
//! own request through the chat, so it stays, and the app says that too: it can't tell that from a
//! chat that rewrote the edit without the list, or wrote from what it read before the user's change.
//! A value that can't go back without breaking the edit (a speed that would overlap the next clip)
//! stays the chat's, and the app says so; Undo takes back the chat's whole write. A clip's speed and
//! the end it trimmed are one change in the dock, on the clip and on its linked half, so they go back
//! together or not at all: the app never leaves a clip at one party's speed with the other's end.
use serde::Serialize;
use serde_json::{Map, Value, json};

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

/// A hand-set value the chat changed that the app couldn't put back: the edit wouldn't be valid
/// with it (`why`, in validate's words). The chat's value stays.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NotKept {
    pub item: String,
    pub field: String,
    /// The user's value, which isn't there now (null when they had none there).
    pub value: Value,
    pub why: String,
}

/// A path the user had set by hand that the chat's write took off the item's list: the value is
/// the chat's to set from now on. Said, because a rewrite without the list, or a write from an
/// older read, looks the same as the user's own request.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Released {
    pub item: String,
    pub field: String,
    /// The user's value before the write (null when they had none there).
    pub value: Value,
    /// Whether the write also changed the value.
    pub changed: bool,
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
    pub not_kept: Vec<NotKept>,
    pub released: Vec<Released>,
    pub replaced: Vec<Replaced>,
    /// The items whose list the chat's write left out: the app put it back as it was (a write
    /// that leaves the list out releases nothing; 0.8.3). The file needs writing for those too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relisted: Vec<String>,
}

impl ByHand {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.not_kept.is_empty() && self.released.is_empty() && self.replaced.is_empty() && self.relisted.is_empty()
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

/// One value to put back: on which item, where, the user's, and the chat's (to restore if it
/// can't go back).
struct Back {
    item: String,
    path: String,
    theirs: Option<Value>,
    chat: Option<Value>,
}

/// Put back in `after` (an edit as the chat wrote it) each hand-set value of `before` that it
/// changed while the path is still listed, and report those, the paths it took off the list, and
/// the items with hand-set values that it no longer has. Both are edits as JSON (docs/TIMELINE.md
/// section 2). `fits` says whether an edit is valid (or why not): a clip's values (with its linked
/// half's) go back together when the edit stays valid, else one at a time, and a value that would
/// break it stays the chat's. Its speed and end go as one ([`TIMING`]), both or neither.
pub fn keep(before: &Value, after: &mut Value, fits: impl Fn(&Value) -> Result<(), String>) -> ByHand {
    let mut out = ByHand::default();
    // By clip: an item's values with its linked half's, under the pair's first id.
    let mut back: Vec<(String, Vec<Back>)> = Vec::new();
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
        // A write that leaves the list out (no `set_by_hand`, or something that isn't a list) releases
        // nothing: only taking a path off a list it writes does. The list goes back as it was, and
        // its values below.
        if now.get("effects").and_then(|e| e.get(BY_HAND)).and_then(Value::as_array).is_none() {
            if !now.get("effects").is_some_and(Value::is_object) {
                now["effects"] = json!({});
            }
            now["effects"][BY_HAND] = json!(hand);
            out.relisted.push(id.to_owned());
        }
        let still = hand_of(now);
        let mut item_back = Vec::new();
        for path in &hand {
            let (theirs, chat) = (value_at(was, path), value_at(now, path));
            if !still.contains(path) {
                out.released.push(Released { item: id.to_owned(), field: path.clone(), value: theirs.cloned().unwrap_or(Value::Null), changed: !same(theirs, chat) });
            } else if !same(theirs, chat) {
                item_back.push(Back { item: id.to_owned(), path: path.clone(), theirs: theirs.cloned(), chat: chat.cloned() });
            }
        }
        if !item_back.is_empty() {
            let key = was.get("link").and_then(Value::as_str).filter(|l| *l < id).unwrap_or(id);
            match back.iter_mut().find(|(k, _)| k == key) {
                Some((_, values)) => values.extend(item_back),
                None => back.push((key.to_owned(), item_back)),
            }
        }
    }
    let apply = |after: &mut Value, b: &Back, theirs: bool| {
        if let Some(now) = find_mut(after, &b.item) {
            put(now, &b.path, if theirs { b.theirs.as_ref() } else { b.chat.as_ref() });
        }
    };
    let kept = |b: &Back| Kept { item: b.item.clone(), field: b.path.clone(), value: b.theirs.clone().unwrap_or(Value::Null) };
    let timing = |b: &Back| TIMING.contains(&b.path.as_str());
    for (_, values) in back {
        for b in &values {
            apply(after, b, true);
        }
        if fits(after).is_ok() {
            out.kept.extend(values.iter().map(kept));
            continue;
        }
        for b in &values {
            apply(after, b, false);
        }
        // One at a time, the clip's timing (both halves') as one.
        let mut units: Vec<Vec<&Back>> = Vec::new();
        for b in &values {
            if !timing(b) {
                units.push(vec![b]);
            } else if !units.iter().any(|u| u.iter().any(|x| timing(x))) {
                units.push(values.iter().filter(|x| timing(x)).collect());
            }
        }
        for unit in units {
            for b in &unit {
                apply(after, b, true);
            }
            match fits(after) {
                Ok(()) => out.kept.extend(unit.iter().map(|b| kept(b))),
                Err(why) => {
                    for b in &unit {
                        apply(after, b, false);
                    }
                    out.not_kept.extend(unit.iter().map(|b| NotKept { item: b.item.clone(), field: b.path.clone(), value: b.theirs.clone().unwrap_or(Value::Null), why: why.clone() }));
                }
            }
        }
    }
    out
}

/// The keeper's base after the user saved the edit over a chat write whose put-back is still owed
/// (another program held the file when it was looked at). `base` is the edit before the chat's
/// write, `chat` that write, `saved` the user's save, made from it: all as JSON. The save's own
/// changes count as the user's, so the next look puts back only what the chat changed: a listed
/// value the save changed from the chat's is taken into the base, and a path the save took off a
/// list the chat's write still had is the user's own release. Saved more than once, each save's
/// base is the one before.
pub fn owed_base(base: &Value, chat: &Value, saved: &Value) -> Value {
    let mut out = base.clone();
    let find = |t: &Value, id: &str| items(t).find(|i| i.get("id").and_then(Value::as_str) == Some(id)).cloned();
    for was in items(base) {
        let hand = hand_of(was);
        let id = was.get("id").and_then(Value::as_str).unwrap_or_default();
        // An item the chat's write took away is said as replaced on the next look, as before.
        let (false, Some(c)) = (hand.is_empty(), find(chat, id)) else { continue };
        let o = find_mut(&mut out, id).expect("an item of the base");
        let Some(s) = find(saved, id) else {
            // The user's save took it away: nothing of it is owed.
            o["effects"][BY_HAND] = json!([]);
            continue;
        };
        let chat_listed = c.get("effects").and_then(|e| e.get(BY_HAND)).is_some_and(Value::is_array);
        let (chat_hand, saved_hand) = (hand_of(&c), hand_of(&s));
        let mut owed = Vec::new();
        for path in hand {
            if !saved_hand.contains(&path) && chat_listed && chat_hand.contains(&path) {
                continue;
            }
            if !same(value_at(&c, &path), value_at(&s, &path)) {
                put(o, &path, value_at(&s, &path));
            }
            owed.push(path);
        }
        o["effects"][BY_HAND] = json!(owed);
    }
    out
}

/// The paths still owed to the user that a dock save made from `chat` (the edit on disk, whose
/// put-back is owed: another program held the file) can't carry, put on `saved`'s lists. A path
/// the user set by hand in `base` (the keeper's base) is one when the save's item doesn't list it
/// and the docks couldn't show it: the chat's write left the item's list out (so the docks show
/// no pin to release it with), or an earlier save put it there for them (`hidden`; the app keeps
/// its own copy of what it saved). Without it the next look would read the save's list as a
/// release. A path the docks did show (the chat listed it) and the save left off is the user's
/// release, and stays off. Returns the paths put on, as (item, path).
pub fn owed_lists(base: &Value, chat: &Value, saved: &mut Value, hidden: &[(String, String)]) -> Vec<(String, String)> {
    let mut added = Vec::new();
    for was in items(base) {
        let hand = hand_of(was);
        let id = was.get("id").and_then(Value::as_str).unwrap_or_default();
        let Some(c) = items(chat).find(|i| i.get("id").and_then(Value::as_str) == Some(id)) else { continue };
        let chat_listed = c.get("effects").and_then(|e| e.get(BY_HAND)).is_some_and(Value::is_array);
        let chat_hand = hand_of(c);
        let Some(s) = find_mut(saved, id) else { continue };
        let mut list = hand_of(s);
        let mut more = false;
        for path in hand {
            let unseen = !chat_listed || (chat_hand.contains(&path) && hidden.iter().any(|(i, p)| i == id && *p == path));
            if unseen && !list.contains(&path) {
                list.push(path.clone());
                added.push((id.to_owned(), path));
                more = true;
            }
        }
        if more {
            list.sort();
            if !s.get("effects").is_some_and(Value::is_object) {
                s["effects"] = json!({});
            }
            s["effects"][BY_HAND] = json!(list);
        }
    }
    added
}

/// The paths a dock sets as one change: Edit's Speed sets a clip's speed and, when the clip would
/// run into the next one, trims its end; on the clip and on its linked half. They go back together.
pub const TIMING: [&str; 2] = ["item.speed", "item.out"];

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

    /// 0.8.3: a write that leaves an item's list out (no `set_by_hand`, or no effects at all)
    /// releases nothing; the list and its values go back. A list written without a path releases it.
    #[test]
    fn a_write_that_leaves_the_list_out_releases_nothing() {
        let before = edit(json!([{ "id": "c1", "kind": "clip", "speed": 2.0, "effects": { "exposure": 0.4, "set_by_hand": ["exposure", "item.speed"] } }]));
        for now in [json!({ "id": "c1", "kind": "clip", "effects": { "exposure": 0.9 } }), json!({ "id": "c1", "kind": "clip" })] {
            let mut after = edit(json!([now]));
            let r = keep(&before, &mut after, |_| Ok(()));
            assert!(r.released.is_empty(), "{:?}", r.released);
            assert_eq!(r.relisted, ["c1"]);
            assert_eq!(after["tracks"][0]["items"][0]["effects"], json!({ "exposure": 0.4, "set_by_hand": ["exposure", "item.speed"] }));
            assert_eq!(after["tracks"][0]["items"][0]["speed"], json!(2.0));
        }
        let mut after = edit(json!([{ "id": "c1", "kind": "clip", "speed": 2.0, "effects": { "exposure": 0.9, "set_by_hand": ["item.speed"] } }]));
        let r = keep(&before, &mut after, |_| Ok(()));
        assert_eq!((r.released.len(), r.relisted.len(), after["tracks"][0]["items"][0]["effects"]["exposure"].clone()), (1, 0, json!(0.9)));
    }

    /// 0.9.0 review S2: the chat set c1's exposure (listed) and warmth (listed) and the put-back was
    /// held; the user then saved from the chat's write: warmth changed in the dock, contrast taken
    /// off the list. The next look puts back exposure only.
    #[test]
    fn a_save_over_an_owed_put_back_keeps_its_own_changes() {
        let fx = |e: f64, w: f64, c: f64, list: Value| json!([{ "id": "c1", "kind": "clip", "effects": { "exposure": e, "warmth": w, "contrast": c, "set_by_hand": list } }, { "id": "c2", "kind": "clip", "effects": { "exposure": 0.1, "set_by_hand": ["exposure"] } }]);
        let base = edit(fx(0.4, 0.2, 0.3, json!(["contrast", "exposure", "warmth"])));
        let chat = edit(fx(0.9, 0.8, 0.3, json!(["contrast", "exposure", "warmth"])));
        let mut saved = edit(fx(0.9, 0.5, 0.3, json!(["exposure", "warmth"])));
        saved["tracks"][0]["items"].as_array_mut().unwrap().pop();
        let owed = owed_base(&base, &chat, &saved);
        assert_eq!(owed["tracks"][0]["items"][0]["effects"], json!({ "exposure": 0.4, "warmth": 0.5, "contrast": 0.3, "set_by_hand": ["exposure", "warmth"] }));
        assert_eq!(owed["tracks"][0]["items"][1]["effects"]["set_by_hand"], json!([]), "c2, taken away by the save, owes nothing");
        let r = keep(&owed, &mut saved, |_| Ok(()));
        assert_eq!(r.kept.iter().map(|k| k.field.as_str()).collect::<Vec<_>>(), ["exposure"]);
        assert!(r.released.is_empty() && r.replaced.is_empty(), "{r:?}");
        assert_eq!(saved["tracks"][0]["items"][0]["effects"]["warmth"], json!(0.5));
    }

    /// 0.8.3 (K7): a `set_by_hand` that isn't a list (null, a string) is a list left out, not an
    /// empty one: nothing is released.
    #[test]
    fn a_list_that_isnt_a_list_releases_nothing() {
        let before = edit(json!([{ "id": "c1", "kind": "clip", "effects": { "exposure": 0.4, "set_by_hand": ["exposure"] } }]));
        for odd in [Value::Null, json!("exposure"), json!({}), json!(1)] {
            let mut after = edit(json!([{ "id": "c1", "kind": "clip", "effects": { "exposure": 0.9, "set_by_hand": odd } }]));
            let r = keep(&before, &mut after, |_| Ok(()));
            assert!(r.released.is_empty(), "{odd}: {:?}", r.released);
            assert_eq!(after["tracks"][0]["items"][0]["effects"], json!({ "exposure": 0.4, "set_by_hand": ["exposure"] }), "{odd}");
        }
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
            { "id": "c2", "kind": "clip", "effects": { "warmth": 0.6, "set_by_hand": [] } },
            { "id": "c3", "kind": "clip", "effects": { "warmth": 0.9 } }
        ]));
        let r = keep(&before, &mut after, |_| Ok(()));
        assert_eq!(
            r.kept,
            vec![Kept { item: "c1".into(), field: "audio.cleanup".into(), value: json!(1.0) }, Kept { item: "c1".into(), field: "item.speed".into(), value: json!(1.0) }]
        );
        assert!(r.replaced.is_empty());
        assert_eq!(r.released, vec![Released { item: "c2".into(), field: "warmth".into(), value: json!(0.2), changed: true }], "the release is said");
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
        let r = keep(&before, &mut after, |_| Ok(()));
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

    /// An item's values go back together when the edit stays valid with them; otherwise one at a
    /// time, and one that would make it invalid stays the chat's and is said, with why.
    #[test]
    fn a_value_that_would_break_the_edit_stays_the_chats_and_the_rest_go_back() {
        let before = edit(json!([
            { "id": "c1", "kind": "clip", "speed": 0.5, "effects": { "exposure": 0.4, "set_by_hand": ["exposure", "item.speed"] } },
            { "id": "c2", "kind": "clip", "effects": { "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup"] } }
        ]));
        let mut after = edit(json!([
            { "id": "c1", "kind": "clip", "speed": 1.0, "effects": { "exposure": 0.0, "set_by_hand": ["exposure", "item.speed"] } },
            { "id": "c2", "kind": "clip", "effects": { "audio": { "cleanup": 0.35 }, "set_by_hand": ["audio.cleanup"] } }
        ]));
        // Standing in for validate: a slow c1 doesn't fit.
        let fits = |t: &Value| if t["tracks"][0]["items"][0]["speed"] == json!(0.5) { Err("c1 would overlap c2".to_owned()) } else { Ok(()) };
        let r = keep(&before, &mut after, fits);
        let kept: Vec<(&str, &str)> = r.kept.iter().map(|k| (k.item.as_str(), k.field.as_str())).collect();
        assert_eq!(kept, vec![("c1", "exposure"), ("c2", "audio.cleanup")]);
        assert_eq!(r.not_kept, vec![NotKept { item: "c1".into(), field: "item.speed".into(), value: json!(0.5), why: "c1 would overlap c2".into() }]);
        let items: Vec<&Value> = items(&after).collect();
        assert_eq!((items[0]["speed"].clone(), items[0]["effects"]["exposure"].clone()), (json!(1.0), json!(0.4)));
        assert_eq!(items[1]["effects"]["audio"]["cleanup"], json!(1));
    }
}
